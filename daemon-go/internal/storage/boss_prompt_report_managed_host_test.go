//go:build darwin || linux

package storage

import (
	"context"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type lostBossReportService struct {
	*runtimeipc.Client
	reports int
}

func (s *lostBossReportService) ServiceResult(ctx context.Context, epoch uint64, request string, outcome json.RawMessage) (json.RawMessage, error) {
	s.reports++
	record, err := s.Client.ServiceResult(ctx, epoch, request, outcome)
	if err != nil {
		return nil, err
	}
	return record, errors.New("injected lost report reply")
}

// The real host and manager exercise reporting; the mutation is a synthetic
// Boss write, not the unfinished Boss service or its authorization policy.
func TestManagedBossPromptReportAgainstRustHost(t *testing.T) {
	binaryPath := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binaryPath == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	root := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binaryPath, "--root", root, "--namespace", "go-boss-report", "--enable-fake-adapter")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type socketIdentity struct {
		path string
		info os.FileInfo
	}
	var sockets []socketIdentity
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, socket := range sockets {
			if current, err := os.Lstat(socket.path); err == nil && current.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, current) {
				_ = os.Remove(socket.path)
			}
		}
	}()
	var endpoint runtimeipc.Endpoint
	for {
		var err error
		endpoint, err = runtimeipc.ReadEndpoint(root)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socketIdentity{path, info})
				}
			}
			break
		}
		if ctx.Err() != nil {
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	identityData, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct{ Controller string }
	if json.Unmarshal(identityData, &identity) != nil || identity.Controller == "" {
		t.Fatal("fixture identity unavailable")
	}
	registry := &runtimeipc.ControllerRegistry{}
	controller, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer controller.Stop()
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	const session = "10000000-0000-4000-8000-000000000003"
	const requestID = "10000000-0000-4000-8000-000000000004"
	const runtime = "10000000-0000-4000-8000-000000000005"
	ref := runtimeipc.SessionRef{SessionID: session, Generation: 1}
	if _, err = controller.Execute(ctx, "10000000-0000-4000-8000-000000000006", nil, json.RawMessage(`{"op":"admitSession","sessionId":"`+session+`","adapter":"fake","launch":null,"requested":{"options":null}}`)); err != nil {
		t.Fatal(err)
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	grant, err := stream.IssueGrant(ctx, controller.Grant().Epoch, ref, 60000)
	_ = stream.Close()
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(value any) json.RawMessage {
		t.Helper()
		raw, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(raw)))
		if _, err = agent.Write(append(size[:], raw...)); err != nil {
			t.Fatal(err)
		}
		if _, err = io.ReadFull(agent, size[:]); err != nil {
			t.Fatal(err)
		}
		raw = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, err = io.ReadFull(agent, raw); err != nil {
			t.Fatal(err)
		}
		return raw
	}
	if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("fixture agent authentication failed")
	}
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": requestID, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "follow-up", "delivery": "queue"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("fixture request was not forwarded")
	}
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	namespace, instance := controller.Identity()
	link := StableLink{SessionID: source, Namespace: namespace, RuntimeInstance: instance, RuntimeSessionID: session, Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, controller.Grant().Epoch, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, controller.Grant().Epoch, true); err != nil {
		t.Fatal(err)
	}
	live := &LiveSessions{db: db}
	manager := NewStableRuntimeManager(live, registry)
	attachment := &ManagedStableAttachment{manager: manager, taskID: source, owner: controller, attachment: &StableAttachment{live: live, row: link, epoch: controller.Grant().Epoch}}
	manager.attachments[source] = attachment
	service, err := controller.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	requests, err := service.ServiceDrain(ctx, controller.Grant().Epoch, 1000)
	if err != nil || len(requests) != 1 || requests[0].RequestID != requestID {
		t.Fatalf("fixture drain: %v", err)
	}
	request := requests[0]
	var done <-chan error
	err = controller.WithIngressControl(ctx, func() error {
		var err error
		done, err = attachment.StartIngressService(ctx, runtime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
			return json.RawMessage(`{"outcome":"failed","detail":"unexpected generic executor"}`)
		})
		if err != nil {
			return err
		}
		admit := func(extra bool) error {
			_, found, err := manager.commitManagedBossPromptUnderControl(ctx, controller, service, source, target, request, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn, _ string) (bool, error) {
				if extra {
					if _, err := conn.ExecContext(ctx, `CREATE TABLE unexpected_boss_write(value TEXT)`); err != nil {
						return false, err
					}
				}
				err := CertifyBossSnapshotWrite(ctx, conn, `INSERT INTO boss_coordinator VALUES(1,1,1,'{}')`)
				return err == nil, err
			})
			if err == nil && !found {
				return errors.New("fixture admission did not accept the ticket")
			}
			return err
		}
		attachment.mu.Lock()
		err = admit(false)
		attachment.mu.Unlock()
		if !errors.Is(err, errAgentPromptGateBusy) {
			return errors.New("fixture accepted a busy source owner")
		}
		targetLink := StableLink{SessionID: target, Namespace: namespace, RuntimeInstance: instance, RuntimeSessionID: "10000000-0000-4000-8000-000000000007", Generation: 1, Status: "live"}
		manager.mu.Lock()
		manager.attachments[target] = &ManagedStableAttachment{manager: manager, taskID: target, owner: controller, attachment: &StableAttachment{live: live, row: targetLink, epoch: controller.Grant().Epoch}}
		manager.mu.Unlock()
		err = admit(false)
		manager.mu.Lock()
		delete(manager.attachments, target)
		manager.mu.Unlock()
		if err == nil {
			return errors.New("fixture accepted a live queued-ticket target")
		}
		if err = SaveStableLink(ctx, conn, targetLink); err != nil {
			return err
		}
		err = admit(false)
		if _, cleanupErr := conn.ExecContext(ctx, `DELETE FROM stable_runtime_links WHERE session_id=?`, target); cleanupErr != nil {
			return cleanupErr
		}
		if err == nil {
			return errors.New("fixture accepted an unowned target route")
		}
		if err = admit(true); err == nil {
			return errors.New("fixture accepted an uncertified schema change")
		}
		var route string
		if err = conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, source).Scan(&route); err != nil || route != "active" {
			return errors.New("failed admission changed the source route")
		}
		if err = admit(false); err != nil {
			return err
		}
		lost := &lostBossReportService{Client: service}
		if err = manager.reportManagedBossPromptUnderControl(ctx, controller, lost, source, target, request); err == nil || lost.reports != 1 {
			return errors.New("fixture did not simulate a lost report reply")
		}
		if err = manager.reportManagedBossPromptUnderControl(ctx, controller, lost, source, target, request); err != nil || lost.reports != 1 {
			return errors.New("fixture could not recover the completed report")
		}
		return nil
	})
	if done != nil {
		cancel()
		<-done
	}
	if err != nil {
		t.Fatal(err)
	}
}
