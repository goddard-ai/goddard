package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestProviderSwitchReattachesSurvivingRustHostWithoutRoute(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	for _, scenario := range []string{"live provider", "pending output", "confirmed stop", "missing receipt"} {
		t.Run(scenario, func(t *testing.T) {
			root := filepath.Join(t.TempDir(), "private")
			if err := os.Mkdir(root, 0700); err != nil {
				t.Fatal(err)
			}
			cmd := exec.Command(binary, "--root", root, "--namespace", "go-detached-switch", "--enable-fake-devin", "--event-stdin")
			stdin, err := cmd.StdinPipe()
			if err != nil {
				t.Fatal(err)
			}
			stdout, err := cmd.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			type socket struct {
				path string
				info os.FileInfo
			}
			var sockets []socket
			defer func() {
				_ = cmd.Process.Kill()
				_ = cmd.Wait()
				for _, s := range sockets {
					if info, err := os.Lstat(s.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
						_ = os.Remove(s.path)
					}
				}
			}()
			deadline := time.Now().Add(10 * time.Second)
			for {
				endpoint, err := runtimeipc.ReadEndpoint(root)
				if err == nil {
					paths := []string{endpoint.Socket}
					if endpoint.EmergencySocket != nil {
						paths = append(paths, *endpoint.EmergencySocket)
					}
					for _, path := range paths {
						if info, e := os.Lstat(path); e == nil {
							sockets = append(sockets, socket{path, info})
						}
					}
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("host did not start")
				}
				time.Sleep(10 * time.Millisecond)
			}
			raw, err := os.ReadFile(filepath.Join(root, "identity.json"))
			if err != nil {
				t.Fatal(err)
			}
			var identity struct {
				Controller string `json:"controller"`
			}
			if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
				t.Fatal("invalid identity")
			}
			db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
			defer db.Close()
			configuration := `{"type":"configuration","configuration":{"provider":"devin","options":{"mode":"ask"}},"auto_route":false}`
			if _, err = db.Exec(`UPDATE sessions SET provider='devin', task_configuration=? WHERE id=?`, configuration, fixtureID); err != nil {
				t.Fatal(err)
			}
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
			defer cancel()
			live, err := storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			registry := &runtimeipc.ControllerRegistry{}
			manager := storage.NewStableRuntimeManager(live, registry)
			const runtime = "40000000-0000-4000-8000-000000000001"
			const stopCommand = "40000000-0000-4000-8000-000000000002"
			owner, err := manager.Admit(ctx, fixtureID, runtime, root, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 1)
			if err != nil {
				t.Fatal(err)
			}
			if scenario == "confirmed stop" || scenario == "missing receipt" {
				row, err := live.StableLinkForSession(ctx, fixtureID)
				if err != nil || row == nil {
					t.Fatalf("link=%+v err=%v", row, err)
				}
				_, err = db.ExecContext(ctx, `CREATE TABLE go_stable_switch_stops (task_id TEXT PRIMARY KEY, command_id TEXT NOT NULL UNIQUE, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL)`)
				if err != nil {
					t.Fatal(err)
				}
				_, err = db.ExecContext(ctx, `INSERT INTO go_stable_switch_stops VALUES (?,?,?,?,?)`, fixtureID, stopCommand, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
				if err != nil {
					t.Fatal(err)
				}
				if scenario == "confirmed stop" {
					host, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
					if err != nil {
						t.Fatal(err)
					}
					receipt, err := host.Execute(ctx, stopCommand, &runtimeipc.SessionRef{SessionID: runtime, Generation: row.Generation}, json.RawMessage(`{"op":"stopSession"}`))
					if err != nil || !strings.Contains(string(receipt.Disposition), `"kind":"completed"`) {
						t.Fatalf("stop=%s %v", receipt.Disposition, err)
					}
				}
			}
			if scenario == "pending output" {
				_, err = fmt.Fprintln(stdin, `{"sessionId":"`+runtime+`","event":{"kind":"providerFailed","detail":"pending provider failure"}}`)
				if err != nil {
					t.Fatal(err)
				}
				line, err := bufio.NewReader(stdout).ReadString('\n')
				if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
					t.Fatalf("event injection: %s %v", line, err)
				}
			}
			if err = owner.Close(); err != nil {
				t.Fatal(err)
			}
			live, err = storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			manager = storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			backend := &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &StableStartConfig{Manager: manager, Root: root, Credential: identity.Controller, Hello: runtimeipc.CurrentHello()}}
			committed := false
			err = backend.WithProviderSwitch(ctx, fixtureID, "40000000-0000-4000-8000-000000000003", func(stop func() error) error {
				if err := stop(); err != nil {
					return err
				}
				committed = true
				return nil
			})
			if scenario == "missing receipt" {
				if err == nil || committed {
					t.Fatalf("missing receipt=%v committed=%v", err, committed)
				}
			} else if scenario == "confirmed stop" || scenario == "pending output" {
				if !errors.Is(err, storage.ErrSwitchReplayChanged) || committed {
					t.Fatalf("recovery=%v committed=%v", err, committed)
				}
			} else if err != nil || !committed {
				t.Fatalf("stop=%v committed=%v", err, committed)
			}
			link, err := live.StableLinkForSession(ctx, fixtureID)
			if err != nil || (link != nil) != (scenario == "missing receipt" || scenario == "pending output") {
				t.Fatalf("retired link=%+v err=%v", link, err)
			}
			if scenario == "pending output" {
				if link.AppliedSeq == 0 {
					t.Fatal("pending output was not checkpointed")
				}
				value, err := live.Get(fixtureID)
				if err != nil || !strings.Contains(string(value["messages"]), "pending provider failure") {
					t.Fatalf("pending output missing: %s %v", value["messages"], err)
				}
			}
			if scenario == "missing receipt" || scenario == "pending output" {
				probeRegistry := &runtimeipc.ControllerRegistry{}
				probe, err := probeRegistry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
				if err != nil {
					t.Fatal(err)
				}
				stream, err := probe.OpenStream(ctx)
				if err != nil {
					t.Fatal(err)
				}
				defer stream.Close()
				for _, id := range []string{stopCommand, "40000000-0000-4000-8000-000000000003"} {
					receipt, err := stream.Command(ctx, id)
					if err != nil || receipt != nil {
						t.Fatalf("unexpected stop command %s: %+v %v", id, receipt, err)
					}
				}
				if scenario == "pending output" {
					// Retry with the refreshed task after catch-up. No additional
					// output means the surviving provider can now stop normally.
					backend.Start.Manager = storage.NewStableRuntimeManager(live, probeRegistry)
					committed = false
					err = backend.WithProviderSwitch(ctx, fixtureID, "40000000-0000-4000-8000-000000000003", func(stop func() error) error {
						if err := stop(); err != nil {
							return err
						}
						committed = true
						return nil
					})
					if err != nil || !committed {
						t.Fatalf("refreshed switch=%v committed=%v", err, committed)
					}
					link, err = live.StableLinkForSession(ctx, fixtureID)
					if err != nil || link != nil {
						t.Fatalf("refreshed link=%+v err=%v", link, err)
					}
				}
			}
		})
	}
}
