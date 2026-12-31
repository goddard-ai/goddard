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
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestExperimentalAgentPromptIngressAgainstRustHost(t *testing.T) {
	hostBinary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if hostBinary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(hostBinary, "--root", root, "--namespace", "go-agent-prompt", "--enable-fake-adapter")
	if err := host.Start(); err != nil {
		t.Fatal(err)
	}
	var sockets []struct {
		path string
		info os.FileInfo
	}
	defer func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, socket := range sockets {
			if info, err := os.Lstat(socket.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, info) {
				_ = os.Remove(socket.path)
			}
		}
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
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
				if info, e := os.Lstat(path); e == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, struct {
						path string
						info os.FileInfo
					}{path, info})
				}
			}
			break
		}
		if ctx.Err() != nil {
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	data, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(data, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid fixture identity")
	}
	registry := &runtimeipc.ControllerRegistry{}
	owner, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	const hostSession = "10000000-0000-4000-8000-000000000003"
	const runtime = "10000000-0000-4000-8000-000000000004"
	ref := runtimeipc.SessionRef{SessionID: hostSession, Generation: 1}
	if _, err = owner.Execute(ctx, "10000000-0000-4000-8000-000000000005", nil, json.RawMessage(`{"op":"admitSession","sessionId":"`+hostSession+`","adapter":"fake","launch":null,"requested":{"options":null}}`)); err != nil {
		t.Fatal(err)
	}
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	for _, task := range []string{source, target} {
		columns := SessionColumns{ID: task, ProjectID: "10000000-0000-4000-8000-000000000006", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		value, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(value, "detail_loaded")
		if task == target {
			value["provider_cursor"] = map[string]string{"provider": "codex", "threadId": "queue-thread"}
		}
		raw, _ := json.Marshal(value)
		var fields sessionFields
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		write, err := PrepareIndexedNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = write.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
	}
	namespace, instance := owner.Identity()
	link := StableLink{SessionID: source, Namespace: namespace, RuntimeSessionID: hostSession, RuntimeInstance: instance, Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, owner.Grant().Epoch, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, owner.Grant().Epoch, true); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	m := NewStableRuntimeManager(live, registry)
	settingsRoot := t.TempDir()
	settings, err := OpenPartialSettingsOwner(ctx, filepath.Join(settingsRoot, "settings.json"), nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(settingsRoot, "secrets")}, nil)
	if err != nil {
		t.Fatal(err)
	}
	var ready atomic.Bool
	var wakes atomic.Int32
	var deny atomic.Bool
	var authorityGate sync.Mutex
	var authorityBusy atomic.Int32
	if err = m.ConfigureExperimentalAgentPromptIngress(&ExperimentalAgentPromptIngressConfig{Settings: settings, AcquireAuthority: func(context.Context) (AgentPromptAuthorizer, func(), error) {
		if !authorityGate.TryLock() {
			authorityBusy.Add(1)
			return nil, nil, ErrAgentPromptAuthorityBusy
		}
		return func(ctx context.Context, conn *sql.Conn, gotSource, gotTarget string, _ runtimeipc.ForwardedRequest) error {
			if authorityGate.TryLock() {
				authorityGate.Unlock()
				return errors.New("authority gate was not retained through admission")
			}
			if gotSource != source || (gotTarget != "" && gotTarget != target) || deny.Load() {
				return ErrAgentPromptDenied
			}
			if gotTarget == "" {
				return nil
			}
			var count int
			if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, source, target).Scan(&count); err != nil {
				return err
			}
			if count != 2 {
				return ErrAgentPromptDenied
			}
			return nil
		}, authorityGate.Unlock, nil
	}, Schedule: func(task, _, _ string) error {
		if task != target {
			return errors.New("wrong scheduled task")
		}
		wakes.Add(1)
		if !ready.Load() {
			return ErrAgentPromptScheduleUnavailable
		}
		return nil
	}}); err != nil {
		t.Fatal(err)
	}
	a := &ManagedStableAttachment{manager: m, taskID: source, owner: owner, attachment: &StableAttachment{live: live, row: link, epoch: owner.Grant().Epoch}}
	m.attachments[source] = a
	serviceDone, err := a.StartIngressService(ctx, runtime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
		return json.RawMessage(`{"outcome":"failed","detail":"generic executor was used"}`)
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { cancel(); <-serviceDone }()
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	grant, err := stream.IssueGrant(ctx, owner.Grant().Epoch, ref, 60000)
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(v any) json.RawMessage {
		t.Helper()
		raw, err := json.Marshal(v)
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
	if reply := call(map[string]any{"namespace": namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("agent authentication failed")
	}
	inspect, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer inspect.Close()
	const deniedID = "10000000-0000-4000-8000-000000000009"
	send := func(id string) {
		t.Helper()
		subject := map[string]any{"type": "agentPrompt", "threadId": " queue-thread ", "provider": "codex", "prompt": "hello", "delivery": "queue"}
		if id == deniedID {
			delete(subject, "threadId")
			subject["taskId"] = target
		}
		reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": id, "class": "cli", "subject": subject, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
		if !strings.Contains(string(reply), `"response":"ingress"`) {
			t.Fatalf("ingress: %s", reply)
		}
	}
	waitState := func(id, want string) {
		t.Helper()
		for {
			item, err := inspect.ServiceIngressInspect(ctx, owner.Grant().Epoch, ref, id)
			if err != nil {
				t.Fatal(err)
			}
			var state struct {
				State string `json:"state"`
			}
			if item != nil && json.Unmarshal(item.Disposition, &state) == nil && state.State == want {
				return
			}
			if ctx.Err() != nil {
				t.Fatalf("request %s did not reach %s", id, want)
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	const malformedID = "10000000-0000-4000-8000-000000000010"
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": malformedID, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "  ", "delivery": "queue"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("malformed prompt was not forwarded by fixture")
	}
	waitState(malformedID, "failed")
	const disabledID = "10000000-0000-4000-8000-000000000007"
	send(disabledID)
	waitState(disabledID, "failed")
	var disabledReceipts int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, disabledID).Scan(&disabledReceipts); err != nil || disabledReceipts != 0 {
		t.Fatalf("disabled request entered generic receipt path: %d %v", disabledReceipts, err)
	}
	if err = settings.Replace(ctx, []byte(`{"agent_tools_enabled":true}`), nil); err != nil {
		t.Fatal(err)
	}
	const requestID = "10000000-0000-4000-8000-000000000008"
	authorityGate.Lock()
	send(requestID)
	for authorityBusy.Load() == 0 {
		if ctx.Err() != nil {
			authorityGate.Unlock()
			t.Fatal("busy authority was not observed")
		}
		time.Sleep(10 * time.Millisecond)
	}
	item, err := inspect.ServiceIngressInspect(ctx, owner.Grant().Epoch, ref, requestID)
	if err != nil || item == nil || !strings.Contains(string(item.Disposition), `"forwarded"`) {
		authorityGate.Unlock()
		t.Fatalf("busy authority resolved the request: %+v %v", item, err)
	}
	var busyReceipts int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&busyReceipts); err != nil || busyReceipts != 0 {
		authorityGate.Unlock()
		t.Fatalf("busy authority recorded admission: %d %v", busyReceipts, err)
	}
	authorityGate.Unlock()
	for wakes.Load() == 0 {
		if ctx.Err() != nil {
			t.Fatal("target was not scheduled")
		}
		time.Sleep(10 * time.Millisecond)
	}
	item, err = inspect.ServiceIngressInspect(ctx, owner.Grant().Epoch, ref, requestID)
	if err != nil || item == nil || !strings.Contains(string(item.Disposition), `"forwarded"`) {
		t.Fatalf("unavailable target was acknowledged: %+v %v", item, err)
	}
	// A fresh lookup now selects the sender. Receipt replay must still
	// schedule the admitted recipient, without a second queue insertion.
	live.mu.Lock()
	live.sessions[source]["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"queue-thread"}`)
	live.sessions[target]["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"different"}`)
	live.mu.Unlock()
	ready.Store(true)
	waitState(requestID, "completed")
	queued, err := live.AgentQueuedMessages(target)
	if err != nil || len(queued) != 1 || !strings.Contains(string(queued[0]), requestID) {
		t.Fatalf("queued prompt: %s %v", queued, err)
	}
	if activeRuntime, err := LoadActiveDaemonRoute(ctx, conn, source); err != nil || activeRuntime != runtime {
		t.Fatalf("authenticated prompt invalidated source route: %q %v", activeRuntime, err)
	}
	deny.Store(true)

	send(deniedID)
	waitState(deniedID, "failed")
	queued, err = live.AgentQueuedMessages(target)
	if err != nil || len(queued) != 1 {
		t.Fatalf("denied prompt changed queue: %s %v", queued, err)
	}
}
