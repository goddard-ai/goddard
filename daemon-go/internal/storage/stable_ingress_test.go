package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStableIngressReceiptsProtectEffects(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000001"
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"fixture"}`)}
	var calls atomic.Int32
	execute := func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		calls.Add(1)
		return json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`)
	}
	var wg sync.WaitGroup
	for range 12 {
		wg.Add(1)
		go func() { defer wg.Done(); ServeStableIngress(ctx, db, task, session, request, 42, execute) }()
	}
	wg.Wait()
	if calls.Load() != 1 {
		t.Fatalf("executed %d times", calls.Load())
	}
	got := ServeStableIngress(ctx, db, task, session, request, 43, execute)
	if !strings.Contains(string(got), `"outcome":"completed"`) || calls.Load() != 1 {
		t.Fatalf("receipt replay: %s, calls %d", got, calls.Load())
	}
	foreign := request
	foreign.Session.Generation++
	if got := ServeStableIngress(ctx, db, task, session, foreign, 43, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
		t.Fatalf("foreign session: %s", got)
	}
	if got := ServeStableIngress(ctx, db, "10000000-0000-4000-8000-000000000004", session, request, 43, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
		t.Fatalf("foreign receipt owner: %s", got)
	}
	// The same table and outcome shape are used by the Rust daemon. A receipt
	// written before takeover must suppress a new execution in Go.
	rustID := "10000000-0000-4000-8000-000000000006"
	if _, err := db.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?, ?, ?, ?, ?, ?)`, rustID, task, 1, "cli", `{"detail":"daemon execution accepted; outcome requires reconciliation","outcome":"uncertain"}`, 40); err != nil {
		t.Fatal(err)
	}
	rustRequest := request
	rustRequest.RequestID = rustID
	if got := ServeStableIngress(ctx, db, task, session, rustRequest, 43, execute); !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 1 {
		t.Fatalf("existing Rust-format receipt reexecuted: %s", got)
	}

	request.RequestID = "10000000-0000-4000-8000-000000000005"
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER fail_ingress_result BEFORE UPDATE ON stable_runtime_receipts BEGIN SELECT RAISE(FAIL, 'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	got = ServeStableIngress(ctx, db, task, session, request, 44, execute)
	if !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 2 {
		t.Fatalf("lost result: %s, calls %d", got, calls.Load())
	}
	got = ServeStableIngress(ctx, db, task, session, request, 45, execute)
	if !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 2 {
		t.Fatalf("lost result reexecuted: %s, calls %d", got, calls.Load())
	}
}
