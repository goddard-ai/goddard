//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// A real host keeps the CLI request alive while its Go owner is killed after
// the answer intent or metadata transaction, before the receipt is committed.
func TestAgentRenameSurvivesGoOwnerCrash(t *testing.T) {
	hostBin, agentBin := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY"), os.Getenv("GODDARD_AGENT_CLI_BINARY")
	if hostBin == "" || agentBin == "" {
		t.Skip("set runtime fixture and agent CLI binaries")
	}
	for _, phase := range []string{"intent", "intent-deny", "applied", "receipt", "receipt-deny"} {
		t.Run(phase, func(t *testing.T) {
			root := t.TempDir()
			hostRoot := filepath.Join(root, "runtime")
			if err := os.Mkdir(hostRoot, 0700); err != nil {
				t.Fatal(err)
			}
			host := exec.Command(hostBin, "--root", hostRoot, "--namespace", "go-rename-crash", "--enable-fake-codex")
			if err := host.Start(); err != nil {
				t.Fatal(err)
			}
			type ownedSocket struct {
				path string
				info os.FileInfo
			}
			var sockets []ownedSocket
			t.Cleanup(func() {
				_ = host.Process.Kill()
				_ = host.Wait()
				for _, socket := range sockets {
					if info, err := os.Lstat(socket.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(info, socket.info) {
						_ = os.Remove(socket.path)
					}
				}
			})
			deadline := time.Now().Add(15 * time.Second)
			for {
				if endpoint, err := runtimeipc.ReadEndpoint(hostRoot); err == nil {
					paths := []string{endpoint.Socket}
					if endpoint.EmergencySocket != nil {
						paths = append(paths, *endpoint.EmergencySocket)
					}
					for _, path := range paths {
						if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
							sockets = append(sockets, ownedSocket{path, info})
						}
					}
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("host endpoint unavailable")
				}
				time.Sleep(10 * time.Millisecond)
			}
			db := seedHydrationDB(t, root, true, false, false, false)
			config := `{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"ask"}},"auto_route":false}`
			if _, err := db.Exec(`UPDATE sessions SET task_configuration=? WHERE id=?`, config, fixtureID); err != nil {
				t.Fatal(err)
			}
			if err := db.Close(); err != nil {
				t.Fatal(err)
			}
			agentDir := filepath.Join(root, "agent")
			marker := filepath.Join(root, "marker")
			type child struct {
				cmd    *exec.Cmd
				input  io.WriteCloser
				events <-chan crashAskMessage
			}
			start := func(runtime, pause string) child {
				t.Helper()
				cmd := exec.Command(os.Args[0], "-test.run=^TestAgentAskCrashHelper$")
				cmd.Env = append(os.Environ(), "GODDARD_ASK_CRASH_HELPER=1", "RENAME_TEST_MODE=1", "ASK_TEST_DATA="+root, "ASK_TEST_HOST="+hostRoot, "ASK_TEST_AGENT_DIR="+agentDir, "ASK_TEST_AGENT_BIN="+agentBin, "ASK_TEST_RUNTIME="+runtime)
				if pause == "intent" || pause == "intent-deny" {
					cmd.Env = append(cmd.Env, "RENAME_TEST_INTENT_MARKER="+marker)
				}
				if pause == "intent-deny" || pause == "receipt-deny" {
					cmd.Env = append(cmd.Env, "RENAME_TEST_DENY=1")
				}
				if pause == "applied" || pause == "receipt" || pause == "receipt-deny" {
					cmd.Env = append(cmd.Env, "RENAME_TEST_APPLIED_MARKER="+marker)
				}
				input, err := cmd.StdinPipe()
				if err != nil {
					t.Fatal(err)
				}
				output, err := cmd.StdoutPipe()
				if err != nil {
					t.Fatal(err)
				}
				if err = cmd.Start(); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
				events := make(chan crashAskMessage, 32)
				go func() {
					defer close(events)
					scanner := bufio.NewScanner(output)
					for scanner.Scan() {
						var event crashAskMessage
						if json.Unmarshal(scanner.Bytes(), &event) == nil {
							events <- event
						}
					}
				}()
				return child{cmd, input, events}
			}
			await := func(c child, kind string) crashAskMessage {
				t.Helper()
				for {
					select {
					case event, ok := <-c.events:
						if !ok {
							t.Fatalf("owner exited before %s", kind)
						}
						if event.Kind == "ingressStopped" || event.Kind == "pumpStopped" {
							t.Fatalf("owner stopped: %s", event.Error)
						}
						if event.Kind == kind || event.Kind == "event" && event.Event == kind {
							return event
						}
					case <-time.After(15 * time.Second):
						t.Fatalf("timed out waiting for %s", kind)
					}
				}
			}
			first := start("10000000-0000-4000-8000-000000000041", phase)
			await(first, "ready")
			ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
			defer cancel()
			cli := exec.CommandContext(ctx, agentBin, "rename", "Recovered title")
			cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + root, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(agentDir, "ingress.json"), "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000045"}
			type cliResult struct {
				output []byte
				err    error
			}
			cliDone := make(chan cliResult, 1)
			go func() { output, err := cli.CombinedOutput(); cliDone <- cliResult{output, err} }()
			var card string
			for card == "" {
				select {
				case event, ok := <-first.events:
					if !ok || event.Kind == "ingressStopped" || event.Kind == "pumpStopped" {
						t.Fatalf("owner stopped before permission: %+v", event)
					}
					if event.Kind == "event" && event.Event == "permission" {
						card = event.Card
					}
				case result := <-cliDone:
					t.Fatalf("CLI exited before permission: %s %v", result.output, result.err)
				case <-time.After(15 * time.Second):
					t.Fatal("permission unavailable")
				}
			}
			if !strings.HasPrefix(card, "agent-rename-") {
				t.Fatalf("invalid card %q", card)
			}
			if _, err := io.WriteString(first.input, card+"\n"); err != nil {
				t.Fatal(err)
			}
			deadline = time.Now().Add(10 * time.Second)
			for {
				if _, err := os.Stat(marker); err == nil {
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("transaction marker unavailable")
				}
				select {
				case result := <-cliDone:
					t.Fatalf("CLI completed before crash: %s %v", result.output, result.err)
				default:
				}
				time.Sleep(10 * time.Millisecond)
			}
			check, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
			if err != nil {
				t.Fatal(err)
			}
			defer check.Close()
			var title, outcome string
			var applied, revision int
			if err = check.QueryRow(`SELECT s.title,s.metadata_revision,i.applied,r.outcome FROM sessions s JOIN go_stable_rename_intents i ON i.task_id=s.id JOIN stable_runtime_receipts r ON r.request_id=i.request_id WHERE i.card_id=?`, card).Scan(&title, &revision, &applied, &outcome); err != nil {
				t.Fatal(err)
			}
			appliedPhase := phase == "applied" || phase == "receipt"
			if !strings.Contains(outcome, `"outcome":"uncertain"`) || !appliedPhase && (title != "Task" || applied != 0) || appliedPhase && (title != "Recovered title" || applied != 1) {
				t.Fatalf("before crash: %q revision=%d applied=%d outcome=%s", title, revision, applied, outcome)
			}
			receiptPhase := phase == "receipt" || phase == "receipt-deny"
			if receiptPhase {
				if err = syscall.Kill(host.Process.Pid, syscall.SIGSTOP); err != nil {
					t.Fatal(err)
				}
				defer syscall.Kill(host.Process.Pid, syscall.SIGCONT)
				if err = os.WriteFile(marker+".release", []byte("release"), 0600); err != nil {
					t.Fatal(err)
				}
				deadline = time.Now().Add(10 * time.Second)
				wantOutcome := `"outcome":"completed"`
				if phase == "receipt-deny" {
					wantOutcome = `"outcome":"failed"`
				}
				for {
					if err = check.QueryRow(`SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, "10000000-0000-4000-8000-000000000045").Scan(&outcome); err == nil && strings.Contains(outcome, wantOutcome) {
						break
					}
					if time.Now().After(deadline) {
						t.Fatalf("receipt not committed before crash: %v", err)
					}
					time.Sleep(10 * time.Millisecond)
				}
			}
			if err = first.cmd.Process.Kill(); err != nil {
				t.Fatal(err)
			}
			_ = first.cmd.Wait()
			if receiptPhase {
				if err = syscall.Kill(host.Process.Pid, syscall.SIGCONT); err != nil {
					t.Fatal(err)
				}
			}
			second := start("10000000-0000-4000-8000-000000000042", "")
			await(second, "ready")
			select {
			case result := <-cliDone:
				denied := phase == "intent-deny" || phase == "receipt-deny"
				if denied && (result.err == nil || !strings.Contains(string(result.output), "declined")) || !denied && result.err != nil {
					t.Fatalf("recovered CLI: %s %v", result.output, result.err)
				}
			case <-ctx.Done():
				t.Fatal("recovered CLI did not finish")
			}
			var afterRevision, afterApplied int
			if err = check.QueryRow(`SELECT s.title,s.metadata_revision,i.applied FROM sessions s JOIN go_stable_rename_intents i ON i.task_id=s.id WHERE i.card_id=?`, card).Scan(&title, &afterRevision, &afterApplied); err != nil {
				t.Fatal(err)
			}
			denied := phase == "intent-deny" || phase == "receipt-deny"
			if denied && (title != "Task" || afterApplied != 0 || afterRevision != revision) || !denied && (title != "Recovered title" || afterApplied != 1) || appliedPhase && afterRevision != revision || phase == "intent" && afterRevision != revision+1 {
				t.Fatalf("after crash: %q revision=%d before=%d applied=%d", title, afterRevision, revision, afterApplied)
			}
		})
	}
}
