//go:build darwin || linux

package main

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/gorilla/websocket"
)

func TestFixtureBossDispatchSurvivesProcessRestart(t *testing.T) {
	testBossProcessRestart(t, false)
}

func TestFixtureBossOutcomeCancellationAfterRestart(t *testing.T) {
	if os.Getenv("GODDARD_RUNTIME_HOST_BINARY") == "" {
		t.Skip("requires Rust runtime host")
	}
	testBossProcessRestart(t, true)
}

func testBossProcessRestart(t *testing.T, cancelOutcome bool) {
	hostBinary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	fixtureHost := hostBinary != "" && !cancelOutcome
	if !fixtureHost {
		hostBinary = os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
		if hostBinary == "" {
			t.Skip("set a Rust runtime fixture or runtime host binary")
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	root, _ := prepareFixture(t)
	project := filepath.Join(root, "project")
	if err := os.Mkdir(project, 0700); err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000&_journal_mode=WAL&_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err = db.ExecContext(ctx, `UPDATE projects SET path=? WHERE id=?`, project, fixtureProject); err != nil {
		t.Fatal(err)
	}
	const supervisor = "20000000-0000-4000-8000-000000000010"
	const persona = "20000000-0000-4000-8000-000000000011"
	raw := json.RawMessage(`{"revision":1,"identity":{"id":"` + supervisor + `","name":"Boss"},"sessionId":"` + supervisor + `","employeePersonaId":"` + persona + `","personas":[{"id":"` + persona + `","defaultPurpose":"building","permissions":{}}],"employees":[]}`)
	if _, err = boss.SaveSnapshot(ctx, db, nil, raw); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER interrupt_boss_confirmation BEFORE UPDATE ON boss_coordinator WHEN NEW.revision=4 BEGIN SELECT RAISE(ABORT,'test interrupted confirmation'); END`); err != nil {
		t.Fatal(err)
	}

	hostRoot := filepath.Join(t.TempDir(), "host")
	if fixtureHost {
		if err = os.Mkdir(hostRoot, 0700); err != nil {
			t.Fatal(err)
		}
	}
	provider := "/fixture/provider"
	hostArgs := []string{"--root", hostRoot, "--namespace", "go-boss-process-restart", "--enable-fake-codex"}
	if !fixtureHost {
		script, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
		if err != nil {
			t.Fatal(err)
		}
		provider = filepath.Join(root, "codex-fixture")
		if err = os.WriteFile(provider, script, 0700); err != nil {
			t.Fatal(err)
		}
		hostArgs = []string{"start", "--root", hostRoot, "--namespace", "go-boss-process-restart"}
	}
	host := exec.CommandContext(ctx, hostBinary, hostArgs...)
	if fixtureHost {
		if err = host.Start(); err != nil {
			t.Fatal(err)
		}
		defer func() { _ = host.Process.Kill(); _ = host.Wait() }()
	} else {
		if err = host.Run(); err != nil {
			t.Fatalf("start runtime host: %v", err)
		}
		defer func() {
			drainCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			if err := exec.CommandContext(drainCtx, hostBinary, "drain", "--root", hostRoot, "--namespace", "go-boss-process-restart", "--policy", "forced").Run(); err != nil {
				t.Errorf("drain runtime host: %v", err)
			}
		}()
	}
	waitBossFixtureCondition(t, ctx, func() (bool, error) {
		_, err := runtimeipc.ReadEndpoint(hostRoot)
		return err == nil, nil
	})
	identityJSON, err := os.ReadFile(filepath.Join(hostRoot, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct{ Controller string }
	if json.Unmarshal(identityJSON, &identity) != nil || identity.Controller == "" {
		t.Fatal("runtime controller identity is unavailable")
	}
	start := func() (*exec.Cmd, *bytes.Buffer, string) {
		t.Helper()
		args := []string{"--fixture-dir", root, "--runtime-root", hostRoot, "--fixture-boss-provider-bin", provider}
		cmd := exec.CommandContext(ctx, os.Args[0], append([]string{"-test.run=^TestFixtureHelperProcess$", "--"}, args...)...)
		cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret", "GODDARD_FIXTURE_RUNTIME_CONTROLLER="+identity.Controller)
		stderr := &bytes.Buffer{}
		cmd.Stderr = stderr
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = cmd.Start(); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
			if t.Failed() {
				t.Logf("fixture stderr: %s", stderr)
			}
		})
		var ready struct{ Address string }
		if err = json.NewDecoder(stdout).Decode(&ready); err != nil || ready.Address == "" {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
			t.Fatalf("fixture never became ready: %v %s", err, stderr)
		}
		return cmd, stderr, ready.Address
	}
	first, firstLog, address := start()
	task := summonFixtureActor(t, ctx, address, project)
	var command, hostSession string
	waitBossFixtureCondition(t, ctx, func() (bool, error) {
		err := db.QueryRowContext(ctx, `SELECT submit_command_id,runtime_session_id FROM go_stable_submission_intents WHERE task_id=? AND state='recorded'`, task).Scan(&command, &hostSession)
		if errors.Is(err, sql.ErrNoRows) || (err != nil && strings.Contains(err.Error(), "no such table")) {
			return false, nil
		}
		return err == nil, err
	})
	if !fixtureHost {
		// The deterministic provider's final pre-restart event is the
		// "waiting" delta. Wait for that checkpoint before killing the Go
		// process so this test interrupts Boss confirmation only.
		waitBossFixtureCondition(t, ctx, func() (bool, error) {
			var checkpointed bool
			err := db.QueryRowContext(ctx, `SELECT EXISTS (SELECT 1 FROM messages m JOIN stable_runtime_links l ON l.session_id=m.session_id WHERE m.session_id=? AND m.content='waiting' AND l.status='live')`, task).Scan(&checkpointed)
			return checkpointed, err
		})
	}
	_ = first.Process.Kill()
	_ = first.Wait()
	before, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(before), `"state":"dispatching"`) {
		t.Fatalf("dispatch did not reach interrupted confirmation: %v %s", err, firstLog)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER interrupt_boss_confirmation`); err != nil {
		t.Fatal(err)
	}
	var linkStatus string
	if err = db.QueryRowContext(ctx, `SELECT status FROM stable_runtime_links WHERE session_id=?`, task).Scan(&linkStatus); err != nil || linkStatus != "live" {
		t.Fatalf("provider did not survive the first fixture process: status=%q err=%v", linkStatus, err)
	}
	second, _, secondAddress := start()
	waitBossFixtureCondition(t, ctx, func() (bool, error) {
		state, _, err := boss.ReadSnapshot(ctx, db)
		return strings.Contains(string(state), `"state":"working"`), err
	})
	if replay := summonFixtureActor(t, ctx, secondAddress, project); replay != task {
		t.Fatalf("summon retry changed task from %s to %s", task, replay)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	intents, err := storage.ListStableSubmissionIntents(ctx, conn, task)
	if err != nil || len(intents) != 1 || intents[0].Submission.SubmitCommandID != command || intents[0].RuntimeSessionID != hostSession {
		t.Fatalf("restart changed provider dispatch: intents=%d err=%v", len(intents), err)
	}
	if !fixtureHost {
		starts, err := os.ReadFile(filepath.Join(project, "provider-starts.txt"))
		if err != nil || len(strings.Fields(string(starts))) != 1 {
			t.Fatalf("runtime start count across restart: %d err=%v", len(strings.Fields(string(starts))), err)
		}
	}
	if !fixtureHost {
		if cancelOutcome {
			state, _, err := boss.ReadSnapshot(ctx, db)
			var doc struct{ Outcomes []struct{ ID string } }
			if err != nil || json.Unmarshal(state, &doc) != nil || len(doc.Outcomes) != 1 {
				t.Fatal("missing outcome", err)
			}
			requestFixtureBoss(t, ctx, secondAddress, map[string]any{"type": "setOutcomeState", "outcome": doc.Outcomes[0].ID, "state": "cancelled"}, "state")
		} else {
			requestFixtureBoss(t, ctx, secondAddress, map[string]any{
				"type": "control", "sessionId": task, "action": map[string]string{"type": "stop"},
			}, "saved")
		}
		state, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil || !strings.Contains(string(state), `"state":"expired"`) || !strings.Contains(string(state), `"cancelled":true`) {
			t.Fatalf("stop did not settle: %s, err=%v", state, err)
		}
		link, err := storage.LoadStableLink(ctx, conn, task)
		if err != nil || link != nil {
			t.Fatalf("unexpected link after stop: %+v, err=%v", link, err)
		}
		intents, err = storage.ListStableSubmissionIntents(ctx, conn, task)
		if err != nil || len(intents) != 1 || intents[0].Receipt == nil ||
			!strings.Contains(string(intents[0].Receipt.Disposition), `"state":"terminal"`) {
			t.Fatalf("provider turn did not settle before termination: %+v, err=%v", intents, err)
		}
	}
	_ = second.Process.Kill()
	_ = second.Wait()
}

func summonFixtureActor(t *testing.T, ctx context.Context, address, project string) string {
	t.Helper()
	const summon = "20000000-0000-4000-8000-000000000014"
	operation := map[string]any{
		"type": "summon", "requestId": summon, "jobTitle": "Fixture dispatch", "project": project, "prompt": "cancel",
		"provider": "codex", "model": "fixture", "workGoal": "actor", "newOutcome": map[string]string{"outcome": "Verify durable dispatch"},
	}
	session := requestFixtureBoss(t, ctx, address, operation, "summoned")
	if session == "" {
		t.Fatal("summon returned no session")
	}
	return session
}

func requestFixtureBoss(t *testing.T, ctx context.Context, address string, operation map[string]any, resultType string) string {
	t.Helper()
	ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	if deadline, ok := ctx.Deadline(); ok {
		_ = ws.SetReadDeadline(deadline)
		_ = ws.SetWriteDeadline(deadline)
	}
	const client = "20000000-0000-4000-8000-000000000012"
	request := "20000000-0000-4000-8000-000000000013"
	if operation["type"] == "control" || operation["type"] == "setOutcomeState" {
		request = "20000000-0000-4000-8000-000000000015"
	}
	if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "clientId": client, "token": "fixture-secret"}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = ws.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": request, "sessionId": fixtureSession,
		"runtimeId": "00000000-0000-0000-0000-000000000000", "command": map[string]any{"type": "boss", "operation": operation}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response struct {
			Type, RequestID string
			Outcome         struct {
				Status  string
				Error   struct{ Message string }
				Payload struct {
					Type   string
					Result struct{ Type, SessionID string }
				}
			}
		}
		if err = ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response.Type != "response" || response.RequestID != request {
			continue
		}
		outcome := response.Outcome
		if outcome.Status != "ok" || outcome.Payload.Type != "boss" || outcome.Payload.Result.Type != resultType {
			t.Fatalf("Boss %v failed: status=%s result=%s error=%s", operation["type"], outcome.Status, outcome.Payload.Result.Type, outcome.Error.Message)
		}
		return outcome.Payload.Result.SessionID
	}
}

func waitBossFixtureCondition(t *testing.T, ctx context.Context, predicate func() (bool, error)) {
	t.Helper()
	ticker := time.NewTicker(20 * time.Millisecond)
	defer ticker.Stop()
	for {
		ready, err := predicate()
		if err != nil {
			t.Fatal(err)
		}
		if ready {
			return
		}
		select {
		case <-ctx.Done():
			t.Fatal(ctx.Err())
		case <-ticker.C:
		}
	}
}
