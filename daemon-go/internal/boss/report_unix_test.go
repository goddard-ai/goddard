//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func reportRoster(t *testing.T) (*PromptAuthorityGate, *sql.DB, string, string, string) {
	t.Helper()
	return reportRosterWithHistory(t, false)
}

func reportRosterWithHistory(t *testing.T, started bool) (*PromptAuthorityGate, *sql.DB, string, string, string) {
	root, ctx := t.TempDir(), t.Context()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { owner.Close() })
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	const coordinator = "10000000-0000-4000-8000-000000000001"
	const employee = "10000000-0000-4000-8000-000000000002"
	const project = "10000000-0000-4000-8000-000000000003"
	initial := json.RawMessage(`{"revision":1,"sessionId":"` + coordinator + `","identity":{"id":"` + project + `"},"employees":[{"sessionId":"` + employee + `","state":"working","ticket":{"generation":1,"reservation":"10000000-0000-4000-8000-000000000004"},"identity":{"name":"Builder"},"jobTitle":"Build","supervisorId":"` + coordinator + `"}]}`)
	if _, err := SaveSnapshot(ctx, db, nil, initial); err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{coordinator, employee} {
		columns := storage.SessionColumns{ID: id, ProjectID: project, Title: "Boss", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, BossManaged: true}
		row, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(row, "detail_loaded")
		if started && id == employee {
			row["messages"] = []any{map[string]any{"id": "30000000-0000-4000-8000-000000000003", "role": "user", "content": "first", "created_at": 1, "streaming": false}}
			row["queued_messages"] = []any{map[string]any{"id": "30000000-0000-4000-8000-000000000004", "content": "parked", "created_at": 2, "source": map[string]any{"agent": map[string]string{"sentBy": coordinator}}}}
		}
		raw, _ := json.Marshal(row)
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		create, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		if err = queueAttemptTransaction(ctx, conn, func() error { return create.Write(ctx, conn) }); err != nil {
			t.Fatal(err)
		}
	}
	conn.Close()
	return gate, db, coordinator, employee, project
}

func TestBossReportBlockerCommitsWithQueue(t *testing.T) {
	ctx := t.Context()
	gate, db, coordinator, employee, project := reportRoster(t)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	live.ReplaceProjects([]storage.Project{{ID: project, Path: "/fixture"}})
	grant, err := EmployeeAgentAuthority(ctx, db, employee)
	if err != nil || grant == nil {
		t.Fatal(err)
	}
	ctx = grant(ctx)
	fail := true
	deliver := func(ctx context.Context, report storage.BossReport, commit func(context.Context, *sql.Conn) error) error {
		if report.Target != coordinator || report.Sender != employee || !strings.Contains(string(report.Trigger), "/fixture") {
			t.Fatal(report.Target, report.Sender, string(report.Trigger))
		}
		_, err := live.EnqueueBossReport(ctx, nil, report, 7, func(ctx context.Context, conn *sql.Conn) error {
			if err := commit(ctx, conn); err != nil {
				return err
			}
			if fail {
				return errors.New("simulated commit failure")
			}
			return nil
		})
		return err
	}
	for _, bad := range []string{" ", strings.Repeat("界", 1001)} {
		if err = gate.ReportBlocker(ctx, db, employee, bad, live, deliver); err == nil {
			t.Fatal("invalid report accepted")
		}
	}
	if err = gate.ReportBlocker(ctx, db, employee, " blocked ", live, deliver); err == nil || !strings.Contains(err.Error(), "simulated commit failure") {
		t.Fatal(err)
	}
	before, _, err := ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(before), "blocked") {
		t.Fatal("failed report changed roster", err)
	}
	fail = false
	if err = gate.ReportBlocker(ctx, db, employee, " blocked ", live, deliver); err != nil {
		t.Fatal(err)
	}
	after, _, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(after), `"blocker":"blocked"`) {
		t.Fatal("missing blocker", err)
	}
	live, err = storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err = live.BeginSessionUpdate(ctx, coordinator); err != nil {
		t.Fatal(err)
	}
	queue, err := live.AgentQueuedMessages(coordinator)
	if err != nil || len(queue) != 1 {
		t.Fatal(len(queue), err)
	}
	var message struct {
		ID, Content string
		Hidden      bool
		Trigger     struct{ Employee, EventID, Kind string } `json:"report_trigger"`
	}
	if json.Unmarshal(queue[0], &message) != nil || !message.Hidden || message.Trigger.Employee != employee || message.Trigger.Kind != "blocker" || message.Trigger.EventID != message.ID || !strings.HasSuffix(message.Content, ": blocked") {
		t.Fatal(message)
	}
	live.ReplaceProjects([]storage.Project{{ID: project, Path: "/fixture"}})
	// Controller notices are independent of the CLI grant. A failed enqueue
	// must leave the notice pending and a stale reconciliation pass must
	// not enqueue it again after a successful retry.
	const attempt = "10000000-0000-4000-8000-000000000005"
	snapshot, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	pending := strings.Replace(string(snapshot), `"blocker":"blocked"`, `"blocker":"blocked","planBlockers":[{"id":"`+attempt+`","attempt":"`+attempt+`","runtimeGeneration":"`+project+`","binding":{"planId":"`+project+`"},"error":{"kind":"integrity","detail":"plan integrity failure"},"supervisorNotifiedAt":null}]`, 1)
	if _, err = SaveSnapshot(ctx, db, &revision, json.RawMessage(pending)); err != nil {
		t.Fatal(err)
	}
	retry := func() error {
		return gate.DeliverPlanBlockers(t.Context(), db, json.RawMessage(pending), live, deliver)
	}
	fail = true
	if err = retry(); err == nil || !strings.Contains(err.Error(), "simulated commit failure") {
		t.Fatal("expected rollback", err)
	}
	fail = false
	for range 2 {
		if err = retry(); err != nil {
			t.Fatal(err)
		}
	}
	live, err = storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err = live.BeginSessionUpdate(ctx, coordinator); err != nil {
		t.Fatal(err)
	}
	queue, err = live.AgentQueuedMessages(coordinator)
	if err != nil || len(queue) != 2 {
		t.Fatal("incorrect notice count", len(queue), err)
	}
	if json.Unmarshal(queue[1], &message) != nil || message.ID != attempt || !message.Hidden || message.Trigger.EventID != attempt || !strings.Contains(message.Content, "plan integrity failure") {
		t.Fatal(message)
	}
	raw, rev, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	replacement := strings.Replace(string(raw), `"generation":1`, `"generation":2`, 1)
	if _, err = SaveSnapshot(ctx, db, &rev, json.RawMessage(replacement)); err != nil {
		t.Fatal(err)
	}
	if _, err = gate.FileOperation(ctx, db, employee, "readFile", "plans/test.md", "", nil); err == nil || !strings.Contains(err.Error(), "grant expired") {
		t.Fatal(err)
	}
	if err = gate.ReportBlocker(ctx, db, employee, "stale", live, deliver); err == nil || !strings.Contains(err.Error(), "grant expired") {
		t.Fatal(err)
	}
}

func TestReportSteerIntentPreventsDuplicateOpening(t *testing.T) {
	ctx := t.Context()
	gate, db, _, id, _ := reportRoster(t)
	other := "20000000-0000-4000-8000-000000000012"
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	for index, reportID := range []string{"20000000-0000-4000-8000-000000000016", "20000000-0000-4000-8000-000000000017"} {
		trigger, _ := json.Marshal(map[string]string{"eventId": reportID, "employee": other, "kind": "blocker", "boundary": "opening", "employeeName": "Actor", "jobTitle": "Build"})
		prompt := storage.SubmittedPrompt{Message: "blocked", MessageID: reportID, SentByTask: &other, Hidden: true, ReportTrigger: trigger}
		permission, release, err := gate.AuthorizeReport(ctx, id, prompt)
		if err != nil {
			t.Fatal(err)
		}
		defer release()
		delivery := storage.EmployeeSteerDelivery{Turn: "turn", Transport: "sender envelope"}
		if err := permission.Steer(ctx, conn, delivery); err != nil {
			t.Fatal(err)
		}
		release()
		// Reacquire from persisted state just as a fresh drain would.
		permission, release, err = gate.AuthorizeReport(ctx, id, prompt)
		if err != nil {
			t.Fatal(err)
		}
		defer release()
		if err := permission.Steer(ctx, conn, delivery); !errors.Is(err, storage.ErrReportSteerPending) {
			t.Fatal("repeated steer", err)
		}
		if err := permission.Check(ctx, conn); !errors.Is(err, storage.ErrReportSteerPending) {
			t.Fatal("opened uncertain report", err)
		}
		delivery.Accepted = index == 0
		delivery.Rejected = index == 1
		if err := permission.Steer(ctx, conn, delivery); err != nil {
			t.Fatal(err)
		}
		if err := permission.Check(ctx, conn); (delivery.Rejected && err != nil) || (delivery.Accepted && !errors.Is(err, storage.ErrReportSteerPending)) {
			t.Fatal("incorrect report fallback", err)
		}
		release()
	}

}
