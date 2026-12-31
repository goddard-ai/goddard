//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestFixtureBossSummonEnqueuesAndDeduplicatesActor(t *testing.T) {
	ctx := context.Background()
	root, _ := prepareFixture(t)
	project := filepath.Join(root, "project")
	if err := os.Mkdir(project, 0700); err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err = db.Exec(`UPDATE projects SET path=? WHERE id=?`, project, fixtureProject); err != nil {
		t.Fatal(err)
	}
	const persona = "20000000-0000-4000-8000-000000000001"
	const supervisor = "20000000-0000-4000-8000-000000000002"
	const outcome = "20000000-0000-4000-8000-000000000003"
	const requestID = "20000000-0000-4000-8000-000000000004"
	raw := json.RawMessage(`{"revision":1,"identity":{"id":"` + supervisor + `","name":"Boss"},"sessionId":"` + supervisor + `","employeePersonaId":"` + persona + `","personas":[{"id":"` + persona + `","defaultPurpose":"building","permissions":{}}],"outcomes":[{"id":"` + outcome + `","state":"open"}],"employees":[]}`)
	if _, err = boss.SaveSnapshot(ctx, db, nil, raw); err != nil {
		t.Fatal(err)
	}
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	wakes := 0
	runtime := &backend.StableRuntimeBackend{Sessions: live}
	wake := func() { wakes++ }
	broker, err := resourcebroker.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	service := startup.BossSummon(db, runtime, gate, broker, wake, func(path string) (string, error) { return fixtureBossPath(root, path) })
	path, _ := json.Marshal(project)
	command := `{"type":"boss","operation":{"type":"summon","jobTitle":"Work","prompt":"Proceed","resources":{"native_builds":1},"project":` + string(path) + `,"workGoal":"actor","provider":"codex","model":"fixture","outcomeId":"` + outcome + `","requestId":"` + requestID + `"}}`
	req := transport.Request{Command: json.RawMessage(command)}
	for _, invalid := range []string{`{"native_builds":2}`, `{"exclusive":["linux:vm"]}`, `{"desktopInput":1}`, `{"native_builds":null}`, `{"exclusive":[null]}`} {
		req.Command = json.RawMessage(strings.Replace(command, `{"native_builds":1}`, invalid, 1))
		if _, err = service.Handle(ctx, req, ""); err == nil || wakes != 0 {
			t.Fatal("invalid resources queued", invalid, err)
		}
	}
	req.Command = json.RawMessage(command)
	initial, err := service.Handle(ctx, req, "")
	if err != nil || wakes != 1 || !strings.Contains(string(initial), `"queuePosition":1`) {
		t.Fatalf("summon=%s wakes=%d err=%v", initial, wakes, err)
	}
	req.Command = json.RawMessage(strings.Replace(command, `{"native_builds":1}`, `{"exclusive":[],"native_builds":1,"desktop_input":0,"resident_devices":0}`, 1))
	replay, err := service.Handle(ctx, req, "")
	if err != nil || wakes != 1 || string(replay) != string(initial) {
		t.Fatalf("summon replay=%s wakes=%d err=%v", replay, wakes, err)
	}
	req.Command = json.RawMessage(strings.Replace(command, "Proceed", "Different intent", 1))
	if _, err = service.Handle(ctx, req, ""); err == nil {
		t.Fatal("changed summon reused a prior request ID")
	}
	newCommand := strings.Replace(command, `"outcomeId":"`+outcome+`"`, `"newOutcome":{"outcome":"New deliverable","successCriteria":"Tests pass"},"finishesOutcome":true`, 1)
	newCommand = strings.Replace(newCommand, requestID, "20000000-0000-4000-8000-000000000005", 1)
	req.Command = json.RawMessage(newCommand)
	created, err := service.Handle(ctx, req, "")
	if err != nil || wakes != 2 || !strings.Contains(string(created), `"queuePosition":2`) {
		t.Fatalf("new outcome summon=%s wakes=%d err=%v", created, wakes, err)
	}
	state, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(state), `"outcome":"New deliverable"`) || !strings.Contains(string(state), `"finishingAssignment"`) {
		t.Fatalf("new outcome and finishing assignment unavailable: %s %v", state, err)
	}

	var roster struct {
		Employees []struct {
			Ticket struct{ Resources resourcebroker.ResourceSet }
		}
	}
	if json.Unmarshal(state, &roster) != nil || len(roster.Employees) != 2 || roster.Employees[0].Ticket.Resources.NativeBuilds != 1 {
		t.Fatal("ticket lost resource request")
	}
	var response struct {
		Payload struct {
			Result backend.BossSummonResult
		}
	}
	if err = json.Unmarshal(created, &response); err != nil || response.Payload.Result.SessionID == "" {
		t.Fatalf("new summon identity: %v", err)
	}
	control := backend.BossControlBackend{Enabled: func(context.Context) bool { return true },
		StartNow: func(ctx context.Context, caller, task string) (backend.BossSummonResult, error) {
			return startup.BossStartNow(ctx, db, runtime, gate, wake, caller, task)
		},
	}
	press := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"control","sessionId":"` + response.Payload.Result.SessionID + `","action":{"type":"startNow"}}}`)}
	control.SetModel = func(ctx context.Context, caller, task, provider, model string, effort *string) error {
		return runtime.SetBossModel(ctx, db, gate, broker, caller, task, provider, model, effort)
	}
	control.SetWorkspace = func(ctx context.Context, caller, task, workspace string, base *string) error {
		return gate.SetQueuedWorkspace(ctx, db, caller, task, workspace, base)
	}
	edit := func(action, caller string) error {
		req := transport.Request{Command: json.RawMessage(strings.Replace(string(press.Command), `{"type":"startNow"}`, action, 1))}
		_, err := control.Handle(ctx, req, caller)
		return err
	}
	const change = `{"type":"setModel","provider":"codex","model":"gpt-5.5-extra-high"}`
	const worktree = `{"type":"setWorkspace","workspace":"worktree","baseBranch":"main"}`
	for _, invalid := range []string{`{"type":"setWorkspace","workspace":"adopt"}`, `{"type":"setWorkspace","workspace":"worktree","baseBranch":"--help"}`, `{"type":"setModel","provider":"codex","model":"gpt-5.5","reasoningEffort":"bad"}`} {
		if edit(invalid, "") == nil {
			t.Fatal("invalid edit accepted", invalid)
		}
	}
	if edit(change, response.Payload.Result.SessionID) == nil || edit(worktree, response.Payload.Result.SessionID) == nil {
		t.Fatal("employee edited its own ticket")
	}
	if _, err = db.Exec(`CREATE TRIGGER reject_ticket BEFORE UPDATE ON boss_records WHEN NEW.collection='employees' BEGIN SELECT RAISE(ABORT,'ticket rejected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = edit(change, ""); err == nil || !strings.Contains(err.Error(), "ticket rejected") {
		t.Fatal("expected roster rollback", err)
	}
	var model string
	if err = db.QueryRow(`SELECT model FROM sessions WHERE id=?`, response.Payload.Result.SessionID).Scan(&model); err != nil || model != "fixture" {
		t.Fatal("shell escaped rollback", model, err)
	}
	if _, err = db.Exec("DROP TRIGGER reject_ticket"); err != nil {
		t.Fatal(err)
	}
	if err = edit(change, ""); err != nil {
		t.Fatal(err)
	}
	if err = edit(worktree, ""); err != nil {
		t.Fatal(err)
	}
	row, err := live.Get(response.Payload.Result.SessionID)
	if err != nil || string(row["model"]) != `"gpt-5.5"` || string(row["reasoning_effort"]) != `"xhigh"` {
		t.Fatal("live shell disagrees with model edit", err)
	}
	var count int
	if err = db.QueryRow(`SELECT count(*) FROM sessions s JOIN boss_records r ON s.id=json_extract(r.data,'$.sessionId') WHERE r.collection='employees' AND s.id=? AND s.model=json_extract(r.data,'$.ticket.model') AND s.reasoning_effort=json_extract(r.data,'$.ticket.reasoningEffort') AND json_extract(r.data,'$.ticket.baseBranch')='main' AND json_extract(r.data,'$.ticket.workspace')='worktree' AND json_extract(r.data,'$.ticket.humanInteraction')=0 AND s.workspace IS NULL`, response.Payload.Result.SessionID).Scan(&count); err != nil || count != 1 {
		t.Fatal("ticket and shell differ", count, err)
	}
	result, err := control.Handle(ctx, press, "")
	if err != nil || !strings.Contains(string(result), `"forceStart":true`) || !strings.Contains(string(result), `"queuePosition":1`) {
		t.Fatalf("start now result=%s err=%v", result, err)
	}
	_, revision, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = control.Handle(ctx, press, "employee"); err == nil {
		t.Fatal("fixture employee could force admission")
	}
	if _, err = control.Handle(ctx, press, ""); err != nil {
		t.Fatal(err)
	}
	_, repeatedRevision, err := boss.ReadSnapshot(ctx, db)
	if err != nil || repeatedRevision != revision {
		t.Fatalf("repeat changed persisted queue: %d -> %d, err=%v", revision, repeatedRevision, err)
	}

	control.Stop = func(ctx context.Context, _, task string) error {
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		return lease.StopQueuedEmployee(ctx, conn, broker, task, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error {
			return nil
		})
	}
	stop := transport.Request{Command: json.RawMessage(strings.Replace(string(press.Command), `"startNow"`, `"stop"`, 1))}
	// Leave the committed cancellation intent and broker release in place
	// while simulating interruption of the final roster write.
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER interrupt_stop BEFORE UPDATE ON boss_records
		WHEN NEW.collection='employees' AND NEW.lifecycle='expired'
		BEGIN SELECT RAISE(ABORT,'stop interrupted'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = control.Handle(ctx, stop, ""); err == nil || !strings.Contains(err.Error(), "stop interrupted") {
		t.Fatalf("expected interrupted stop settlement, got %v", err)
	}
	pendingSnapshot, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	pending, err := boss.CancelledQueuedEmployeeIDs(pendingSnapshot)
	if err != nil || len(pending) != 1 || pending[0] != response.Payload.Result.SessionID {
		t.Fatalf("persisted pending cancellation = %v, err=%v", pending, err)
	}
	if _, err = control.Handle(ctx, press, ""); err == nil {
		t.Fatal("force start accepted a cancelled ticket")
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER interrupt_stop`); err != nil {
		t.Fatal(err)
	}
	stopped, err := control.Handle(ctx, stop, "")
	if err != nil || !strings.Contains(string(stopped), `"type":"saved"`) {
		t.Fatalf("stop result=%s err=%v", stopped, err)
	}
	snapshot, stopRevision, err := boss.ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(snapshot), `"cause":"stopped"`) || !strings.Contains(string(snapshot), `"state":"expired"`) {
		t.Fatalf("missing stopped employee state: %s, err=%v", snapshot, err)
	}
	if _, err = control.Handle(ctx, stop, ""); err != nil {
		t.Fatal(err)
	}
	_, afterRetry, err := boss.ReadSnapshot(ctx, db)
	if err != nil || afterRetry != stopRevision {
		t.Fatalf("repeat stop changed revision: %d -> %d, err=%v", stopRevision, afterRetry, err)
	}

	// Simulate roster compaction between stop and the supervisor's edit.
	var compaction map[string]json.RawMessage
	var entries []json.RawMessage
	if err = json.Unmarshal(snapshot, &compaction); err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(compaction["employees"], &entries); err != nil {
		t.Fatal(err)
	}
	for i, entry := range entries {
		var record struct{ SessionID string }
		if err = json.Unmarshal(entry, &record); err != nil {
			t.Fatal(err)
		}
		if record.SessionID == response.Payload.Result.SessionID {
			compaction["retiredEmployees"], _ = json.Marshal([]json.RawMessage{entry})
			compaction["employees"], _ = json.Marshal(append(entries[:i], entries[i+1:]...))
			break
		}
	}
	if compaction["retiredEmployees"] == nil {
		t.Fatal("missing stopped actor")
	}
	compacted, err := json.Marshal(compaction)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = boss.SaveSnapshot(ctx, db, &stopRevision, compacted); err != nil {
		t.Fatal(err)
	}
	if err = edit(`{"type":"setModel","provider":"codex","model":"gpt-5.5","reasoningEffort":"high"}`, ""); err != nil {
		t.Fatal(err)
	}
	if err = db.QueryRow(`SELECT count(*) FROM boss_records r JOIN sessions s ON s.id=json_extract(r.data,'$.sessionId') WHERE r.collection='employees' AND s.id=? AND r.lifecycle='queued' AND s.reasoning_effort='high' AND json_extract(r.data,'$.ticket.reasoningEffort')='high' AND json_extract(r.data,'$.ticket.resumeCount')=1 AND json_extract(r.data,'$.ticket.lastResumedCause')='stopped' AND json_extract(r.data,'$.ticket.prompt')='Proceed'`, response.Payload.Result.SessionID).Scan(&count); err != nil || count != 1 {
		t.Fatal("unstarted model revival lost original brief or expiry", count, err)
	}
	_, sessions := live.CatalogSnapshot()
	if len(sessions) != 3 {
		t.Fatalf("task count = %d, want existing task and two summoned employees", len(sessions))
	}
}
