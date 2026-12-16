package storage

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStableAttachmentRejectsUnreconciledInventory(t *testing.T) {
	host := &replayHost{}
	valid, err := host.Reconcile(context.Background(), 1)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{RuntimeInstance: "00000000-0000-4000-8000-000000000006", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", Generation: 1}
	for _, tc := range []struct {
		name, from, to string
		epoch          uint64
		ok             bool
	}{
		{"matching", "", "", 1, true},
		{"stale epoch", "", "", 2, false},
		{"foreign host", `00000000-0000-4000-8000-000000000006`, `00000000-0000-4000-8000-000000000009`, 1, false},
		{"foreign provider", `"adapter":"devin"`, `"adapter":"codex"`, 1, false},
		{"interrupted owner", `"state":"live"`, `"state":"interrupted"`, 1, false},
		{"generation changed", `"generation":1`, `"generation":2`, 1, false},
		{"unapplied ack", `"acknowledged":0`, `"acknowledged":1`, 1, false},
		{"pending request", `"pendingRequests":[]`, `"pendingRequests":["r"]`, 1, false},
		{"held command", `"heldCommands":0`, `"heldCommands":1`, 1, false},
		{"claim", `"claims":[]`, `"claims":[{}]`, 1, false},
		{"ingress", `"pendingIngress":[]`, `"pendingIngress":["x"]`, 1, false},
		{"duplicate epoch", `"epoch":1`, `"epoch":1,"epoch":1`, 1, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			body := string(valid)
			if tc.from != "" {
				body = strings.Replace(body, tc.from, tc.to, 1)
			}
			err := validateStableInventory(json.RawMessage(body), tc.epoch, row, "devin", nil)
			if (err == nil) != tc.ok {
				t.Fatalf("validation err=%v, want success=%v", err, tc.ok)
			}
		})
	}
}

func TestStableAttachmentInventoryAgainstRustFixture(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-attach-fixture", "--enable-fake-adapter")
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
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, err := runtimeipc.ReadEndpoint(root)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not publish endpoint")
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
		t.Fatal("invalid fixture identity")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	client, hello, err := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	grant, err := client.AcquireControl(ctx, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const session = "10000000-0000-4000-8000-000000000001"
	_, err = client.Execute(ctx, runtimeipc.ActionEnvelope{Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, Epoch: grant.Epoch, RetryWindowID: grant.RetryWindowID, CommandID: "10000000-0000-4000-8000-000000000002", Action: json.RawMessage(`{"op":"admitSession","sessionId":"` + session + `","adapter":"fake","launch":null,"requested":{"options":null}}`)})
	if err != nil {
		t.Fatal(err)
	}
	inventory, err := client.Reconcile(ctx, grant.Epoch)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000003", Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, RuntimeSessionID: session, Generation: 1, Status: "live"}
	if err = validateStableInventory(inventory, grant.Epoch, row, "fake", nil); err != nil {
		t.Fatalf("Rust inventory rejected: %v", err)
	}
	resolution, err := StableApprovalResolution("devin", "deny")
	if err != nil {
		t.Fatal(err)
	}
	envelope, err := StableResolveEnvelope(row, grant.Epoch, grant.RetryWindowID, "10000000-0000-4000-8000-000000000004", "unknown-request", resolution)
	if err != nil {
		t.Fatal(err)
	}
	receipt, err := client.Execute(ctx, envelope)
	if err != nil || !strings.Contains(string(receipt.Disposition), `"code":"unknownRequest"`) {
		t.Fatalf("unknown request resolution: %s %v", receipt.Disposition, err)
	}
	recovered, err := client.Command(ctx, envelope.CommandID)
	if err != nil || recovered == nil || string(recovered.Disposition) != string(receipt.Disposition) {
		t.Fatalf("resolution receipt recovery: %+v %v", recovered, err)
	}
	repeated, err := client.Execute(ctx, envelope)
	if err != nil || string(repeated.Disposition) != string(receipt.Disposition) {
		t.Fatalf("resolution command deduplication: %s %v", repeated.Disposition, err)
	}
}

func TestStableRecoveredAckFencesReplacedOwner(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	old := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, AppliedSeq: 2, Status: "live"}
	if err := SaveStableLink(ctx, conn, old); err != nil {
		t.Fatal(err)
	}
	replacement := old
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000004"
	if err := SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	acknowledged := false
	host := testAcknowledger(func(context.Context, uint64, runtimeipc.EventCursor) error { acknowledged = true; return nil })
	err := NewLiveSessions(db).ackStableCursor(ctx, host, 1, old, runtimeipc.EventCursor{SessionID: old.RuntimeSessionID, Generation: old.Generation, Applied: old.AppliedSeq})
	if err == nil || acknowledged {
		t.Fatalf("replaced owner acknowledged: %v", err)
	}
}
