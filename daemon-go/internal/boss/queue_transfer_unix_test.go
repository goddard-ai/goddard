//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestEmployeeTransferredPromptCleanupRechecksTicketAndPreservesOtherQueue(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const moved = "30000000-0000-4000-8000-000000000001"
	const keep = "30000000-0000-4000-8000-000000000002"
	const movedUser = "30000000-0000-4000-8000-000000000005"
	const sender = "30000000-0000-4000-8000-000000000003"
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	migrations, err := filepath.Abs("../../../db/migrations")
	if err != nil {
		t.Fatal(err)
	}
	scripts, err := storage.LoadMigrations(os.DirFS(migrations), ".")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = storage.ApplyMigrations(ctx, conn, scripts); err != nil {
		t.Fatal(err)
	}
	archived := uint64(8)
	columns := storage.SessionColumns{ID: task, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "employee", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, ArchivedAt: &archived, BossManaged: true}
	row, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": "30000000-0000-4000-8000-000000000004", "role": "user", "content": "prior", "created_at": 1, "streaming": false}}
	row["queued_messages"] = []any{map[string]any{"id": moved, "content": "transferred", "created_at": 2, "source": map[string]any{"agent": map[string]string{"sentBy": sender}}}, map[string]any{"id": keep, "content": "keep", "created_at": 3}, map[string]any{"id": movedUser, "content": "old mirror", "created_at": 4}}
	encoded, err := json.Marshal(row)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	if err = conn.Close(); err != nil {
		t.Fatal(err)
	}
	fixture, err := os.ReadFile("../../testdata/boss_queue_order.json")
	if err != nil {
		t.Fatal(err)
	}
	var input struct {
		Employees []json.RawMessage `json:"employees"`
	}
	if err = json.Unmarshal(fixture, &input); err != nil {
		t.Fatal(err)
	}
	employee, err := continuityObject(input.Employees[0])
	if err != nil {
		t.Fatal(err)
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		t.Fatal(err)
	}
	employee["supervisorId"], _ = json.Marshal(sender)
	employee["jobTitle"] = json.RawMessage(`"Fixture work"`)
	ticket["prompt"] = json.RawMessage(`"initial"`)
	ticket["pendingPrompts"] = json.RawMessage(`["transferred","old mirror"]`)
	ticket["transferredPromptIds"], _ = json.Marshal([]string{moved, movedUser})
	employee["ticket"], _ = json.Marshal(ticket)
	state, err := json.Marshal(map[string]any{"revision": 1, "identity": map[string]string{"id": sender}, "employees": []any{employee}})
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	calls := 0
	reject := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error {
		calls++
		if calls == 2 {
			return errors.New("ticket changed")
		}
		return nil
	}
	if _, err = lease.ConsumeEmployeeTransferredPrompts(ctx, db, live, task, 1, reject); err == nil || !strings.Contains(err.Error(), "ticket changed") {
		t.Fatalf("late authority failure: calls=%d err=%v", calls, err)
	}
	snapshot, err := live.Get(task)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(snapshot["queued_messages"]), moved) || string(snapshot["archived_at"]) != "8" {
		t.Fatalf("failed cleanup changed task: %s %s", snapshot["queued_messages"], snapshot["archived_at"])
	}
	mutateCalls := 0
	mutate := func(ctx context.Context, tx *sql.Conn, _, _ json.RawMessage) error {
		mutateCalls++
		if mutateCalls == 2 {
			_, err := tx.ExecContext(ctx, `UPDATE session_details SET data=data WHERE session_id=?`, task)
			return err
		}
		return nil
	}
	if _, err = lease.ConsumeEmployeeTransferredPrompts(ctx, db, live, task, 1, mutate); err == nil {
		t.Fatal("mutating cleanup validator accepted")
	}
	validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
	if _, err = lease.ConsumeEmployeeTransferredPrompts(ctx, db, live, task, 2, validate); err == nil {
		t.Fatal("stale generation accepted")
	}
	broker, err := resourcebroker.New(filepath.Join(root, "broker"))
	if err != nil {
		t.Fatal(err)
	}
	acceptCalls, adoptions := 0, 0
	accept := func(ctx context.Context, prompt, supervisor string, _ storage.BossDispatchIdentity, authorize func(context.Context, *sql.Conn) error) (*ChainWorkspaceEvidence, error) {
		conn, err := db.Conn(ctx)
		if err != nil {
			return nil, err
		}
		defer conn.Close()
		if err = queueAttemptTransaction(ctx, conn, func() error { return authorize(ctx, conn) }); err != nil {
			return nil, err
		}
		acceptCalls++
		if adoptions != 1 || prompt != appendAdoptedWorktreeNotice("initial\n\ntransferred\n\nold mirror", "previous owner") || supervisor != sender {
			t.Fatalf("provider delivery prompt=%q supervisor=%q", prompt, supervisor)
		}
		snapshot, err := live.Get(task)
		if err != nil {
			t.Fatal(err)
		}
		queue := string(snapshot["queued_messages"])
		if strings.Contains(queue, moved) || strings.Contains(queue, movedUser) || !strings.Contains(queue, keep) || string(snapshot["archived_at"]) == "8" {
			t.Fatalf("cleanup before provider delivery: %s %s", queue, snapshot["archived_at"])
		}
		if !strings.Contains(string(snapshot["messages"]), "prior") {
			t.Fatal("cleanup lost transcript")
		}
		return nil, nil
	}
	lease.Close()
	settled, released := 0, 0
	prepare := func(_ context.Context, candidate QueuedEmployeeCandidate) (*QueuedDispatchSession, error) {
		if candidate.SessionID != task || candidate.Generation != 1 {
			t.Fatalf("unexpected candidate: %+v", candidate)
		}
		return &QueuedDispatchSession{
			Validate: validate, Accept: accept, VerifyAcceptance: validate,
			Adopt: func(ctx context.Context, _ *PromptAuthorityLease, authorize func(context.Context, *sql.Conn) error) (string, error) {
				conn, err := db.Conn(ctx)
				if err != nil {
					return "", err
				}
				defer conn.Close()
				err = queueAttemptTransaction(ctx, conn, func() error { return authorize(ctx, conn) })
				if err != nil {
					return "", err
				}
				adoptions++
				return "previous owner", nil
			},
			Settle: func(_ context.Context, _ *PromptAuthorityLease, result QueuedDispatchResult, err error) error {
				settled++
				if err != nil || !result.Launch.Working || !result.Admission.Dispatching || result.Admission.ClaimNeedsReconciliation {
					t.Fatalf("dispatch=%+v err=%v", result, err)
				}
				return nil
			},
			Release: func() { released++ },
		}, nil
	}
	progressed, err := gate.RunQueuedDispatchPass(ctx, db, live, broker, prepare)
	if err != nil || !progressed || acceptCalls != 1 || settled != 1 || released != 1 {
		t.Fatalf("dispatch progressed=%t accepted=%d settled=%d released=%d err=%v", progressed, acceptCalls, settled, released, err)
	}
	progressed, err = gate.RunQueuedDispatchPass(ctx, db, live, broker, prepare)
	if err != nil || progressed || acceptCalls != 1 {
		t.Fatalf("confirmed launch repeated: progressed=%t calls=%d err=%v", progressed, acceptCalls, err)
	}
	conn, err = db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	reloaded, _, err := storage.LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || strings.Contains(string(reloaded["queued_messages"]), moved) || strings.Contains(string(reloaded["queued_messages"]), movedUser) || !strings.Contains(string(reloaded["queued_messages"]), keep) {
		t.Fatalf("persisted queue: %s %v", reloaded["queued_messages"], err)
	}
}
