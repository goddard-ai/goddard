//go:build darwin || linux

package boss

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestDetachedEmployeeRequiresRetirementBeforeAdmission(t *testing.T) {
	for _, human := range []bool{true, false} {
		t.Run(map[bool]string{true: "composer", false: "supervisor"}[human], func(t *testing.T) {
			ctx := t.Context()
			gate, db, owner, task, _ := reportRosterWithHistory(t, true)
			lease, err := gate.TryObserve()
			if err != nil {
				t.Fatal(err)
			}
			defer lease.Close()
			conn, err := db.Conn(ctx)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			input := ControlPrompt{ID: "30000000-0000-4000-8000-000000000009", Delivery: "queue", Prompt: "continue"}
			if !human {
				input.Sender = owner
			}
			link := storage.StableLink{SessionID: task, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000006", RuntimeInstance: "00000000-0000-4000-8000-000000000007", Generation: 1, Status: "live", UpdatedAt: 1}
			if err = storage.SaveStableLink(ctx, conn, link); err != nil {
				t.Fatal(err)
			}
			send := func() ([]string, error) { return lease.QueueDetachedEmployee(ctx, conn, task, input, human) }
			if stale, err := send(); err == nil || len(stale) > 0 {
				t.Fatal("stole live assignment", err)
			}
			if _, err = conn.ExecContext(ctx, "DELETE FROM stable_runtime_links WHERE session_id=?", task); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, "CREATE TRIGGER refuse BEFORE UPDATE ON boss_records BEGIN SELECT RAISE(ABORT,'no receipt'); END"); err != nil {
				t.Fatal(err)
			}
			if stale, err := send(); err == nil || len(stale) > 0 {
				t.Fatal("released reservation after rollback", err)
			}
			if _, err = conn.ExecContext(ctx, "DROP TRIGGER refuse"); err != nil {
				t.Fatal(err)
			}
			stale, err := send()
			if err != nil || len(stale) != 1 {
				t.Fatal("missing retired reservation", stale, err)
			}
			if human {
				if added, _, err := lease.QueueComposerPrompt(ctx, conn, task, input.ID, input.Prompt, input.Delivery); err != nil || added {
					t.Fatal("composer retry duplicated", err)
				}
			}
			raw, _, err := ReadSnapshot(ctx, db)
			var saved struct{ Employees []json.RawMessage }
			if err != nil || json.Unmarshal(raw, &saved) != nil || len(saved.Employees) != 1 {
				t.Fatal("missing employee", err)
			}
			var record struct {
				State  string
				Ticket struct {
					Generation       int
					HumanInteraction bool
					ComposerReceipts []composerReceipt
				}
			}
			if err = json.Unmarshal(saved.Employees[0], &record); err != nil || record.State != "queued" || record.Ticket.Generation != 2 || record.Ticket.HumanInteraction != human || len(record.Ticket.ComposerReceipts) != 1 || record.Ticket.ComposerReceipts[0].Sender != input.Sender {
				t.Fatal("invalid admission", record, err)
			}
			if prompt, _, err := BuildQueuedLaunchPrompt(saved.Employees[0], true, nil); err != nil || prompt != "parked\n\ncontinue" {
				t.Fatal("lost follow-up", prompt, err)
			}
		})
	}
}
