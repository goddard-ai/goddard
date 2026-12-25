package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestDeferredAgentRenameFencesMetadataWrite(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "before", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	projection, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(projection, "detail_loaded")
	raw, _ := json.Marshal(projection)
	var fields sessionFields
	if err = json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	create, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = create.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: liveTestID, Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	const runtime = "10000000-0000-4000-8000-000000000004"
	if err = SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Session: session, GrantID: "10000000-0000-4000-8000-000000000006", Class: "cli", Subject: json.RawMessage(`{"type":"agentRenameSelf","title":"after"}`), DeadlineMS: 12345}
	if claimed, outcome := reserveStableIngress(ctx, db, liveTestID, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, row.Namespace, row.RuntimeInstance, "7"); !claimed {
		t.Fatalf("admission: %s", outcome)
	}
	request.DeferredExecution, request.DeferredOwnerEpoch = true, 7
	authority := runtimeipc.IngressAuthority{Request: request, Namespace: row.Namespace, Instance: row.RuntimeInstance, Epoch: 7}
	ctx = runtimeipc.WithIngressAuthority(ctx, authority)
	const card = "agent-rename-10000000-0000-4000-8000-000000000010"
	cardPayload := json.RawMessage(`{"requestId":"` + card + `","title":"after"}`)
	if _, err = db.ExecContext(ctx, `CREATE TABLE go_stable_rename_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, card_id TEXT NOT NULL UNIQUE, payload_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_rename_card BEFORE INSERT ON go_stable_rename_cards BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = prepareStableAgentRenameCard(ctx, db, row, authority, card, cardPayload); err == nil {
		t.Fatal("failed card persistence was accepted")
	}
	var cardCount int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_rename_cards WHERE request_id=?`, request.RequestID).Scan(&cardCount); err != nil || cardCount != 0 {
		t.Fatalf("failed card left state: %d %v", cardCount, err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER reject_rename_card`); err != nil {
		t.Fatal(err)
	}
	foreign := authority
	foreign.Request.GrantID = "10000000-0000-4000-8000-000000000011"
	if err = prepareStableAgentRenameCard(ctx, db, row, foreign, card, cardPayload); err == nil {
		t.Fatal("foreign grant prepared a rename card")
	}
	if err = prepareStableAgentRenameCard(ctx, db, row, authority, card, cardPayload); err != nil {
		t.Fatal(err)
	}
	var savedCard string
	if err = db.QueryRowContext(ctx, `SELECT payload_json FROM go_stable_rename_cards WHERE request_id=?`, request.RequestID).Scan(&savedCard); err != nil || savedCard != string(cardPayload) {
		t.Fatalf("prepared card: %q %v", savedCard, err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	before, storedColumns, err := live.BeginColdSessionUpdate(ctx, liveTestID)
	if err != nil {
		t.Fatal(err)
	}
	edit, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"rename","title":"after"}`))
	if err != nil {
		t.Fatal(err)
	}
	candidate, err := ApplyTaskMetadataEdit(before, edit)
	if err != nil {
		t.Fatal(err)
	}
	candidate["metadata_revision"] = json.RawMessage(`1`)
	updated, err := TaskMetadataColumns(storedColumns, candidate)
	if err != nil {
		t.Fatal(err)
	}
	change := LiveSessionChange{Expected: before, Candidate: candidate, Columns: updated}
	verifyUnchanged := func() {
		t.Helper()
		var title string
		if err := db.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, liveTestID).Scan(&title); err != nil || title != "before" {
			t.Fatalf("failed write changed title: %q %v", title, err)
		}
		liveSnapshot, err := live.Get(liveTestID)
		if err != nil || string(liveSnapshot["title"]) != `"before"` {
			t.Fatalf("failed write changed live task: %s %v", liveSnapshot["title"], err)
		}
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("rename without answer intent was accepted")
	}
	verifyUnchanged()
	if err = ensureStableRenameIntentSchema(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_rename_intent BEFORE INSERT ON go_stable_rename_intents BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = recordStableAgentRenameIntent(ctx, db, row, runtime, 7, card, "once"); err == nil {
		t.Fatal("failed answer intent was accepted")
	}
	var intentCount int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_rename_intents WHERE request_id=?`, request.RequestID).Scan(&intentCount); err != nil || intentCount != 0 {
		t.Fatalf("failed intent left state: %d %v", intentCount, err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER reject_rename_intent`); err != nil {
		t.Fatal(err)
	}
	if err = recordStableAgentRenameIntent(ctx, db, row, runtime, 7, card, "once"); err != nil {
		t.Fatal(err)
	}
	if err = recordStableAgentRenameIntent(ctx, db, row, runtime, 7, card, "deny"); err == nil {
		t.Fatal("second answer intent replaced the first")
	}
	// A checkpointed receipt permits replacement, but does not authorize replay.
	if claimed, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 8); err != nil || claimed != 1 {
		t.Fatalf("replacement claim: %d %v", claimed, err)
	}
	if err = prepareStableAgentRenameCard(ctx, db, row, authority, "agent-rename-10000000-0000-4000-8000-000000000012", cardPayload); err == nil {
		t.Fatal("old controller prepared a rename card")
	}
	if err = recordStableAgentRenameIntent(ctx, db, row, runtime, 7, card, "once"); err == nil {
		t.Fatal("old controller recorded an answer")
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("old controller wrote the title")
	}
	verifyUnchanged()
	if outcome := completeStableIngress(ctx, db, liveTestID, session, request, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		return ingressOutcome("failed", "old controller stopped")
	}); string(outcome) != string(stableIngressPending) {
		t.Fatalf("old controller settled the receipt: %s", outcome)
	}
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET controller_epoch='7' WHERE task_id=?`, liveTestID); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='8' WHERE request_id=?`, request.RequestID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("old request owner wrote the title")
	}
	verifyUnchanged()
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='7' WHERE request_id=?`, request.RequestID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, json.RawMessage(`{"type":"agentRenameSelf","title":"other"}`), 7, true); err == nil {
		t.Fatal("different rename wrote the title")
	}
	verifyUnchanged()
	for _, changeEvidence := range []struct{ change, restore string }{
		{`UPDATE go_stable_ask_admissions SET grant_id='foreign'`, `UPDATE go_stable_ask_admissions SET grant_id='` + request.GrantID + `'`},
		{`UPDATE go_stable_ask_admissions SET deadline_ms='12346'`, `UPDATE go_stable_ask_admissions SET deadline_ms='12345'`},
		{`UPDATE go_stable_ask_hosts SET namespace='foreign'`, `UPDATE go_stable_ask_hosts SET namespace='host'`},
	} {
		if _, err = db.ExecContext(ctx, changeEvidence.change); err != nil {
			t.Fatal(err)
		}
		if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
			t.Fatal("changed host admission authorized rename")
		}
		verifyUnchanged()
		if _, err = db.ExecContext(ctx, changeEvidence.restore); err != nil {
			t.Fatal(err)
		}
	}
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_rename_intents SET option_id='deny' WHERE request_id=?`, request.RequestID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("denied rename was applied")
	}
	verifyUnchanged()
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_rename_intents SET option_id='once' WHERE request_id=?`, request.RequestID); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_rename_applied BEFORE UPDATE OF applied ON go_stable_rename_intents BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("failed applied marker accepted")
	}
	verifyUnchanged()
	if _, err = db.ExecContext(ctx, `DROP TRIGGER reject_rename_applied`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Subject, 7, true); err != nil {
		t.Fatal(err)
	}
	var applied int
	if err = db.QueryRowContext(ctx, `SELECT applied FROM go_stable_rename_intents WHERE request_id=?`, request.RequestID).Scan(&applied); err != nil || applied != 1 {
		t.Fatalf("rename applied marker: %d %v", applied, err)
	}
	reloaded, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	reloadedBefore, reloadedColumns, err := reloaded.BeginColdSessionUpdate(ctx, liveTestID)
	if err != nil {
		t.Fatal(err)
	}
	replayed, err := ApplyTaskMetadataEdit(reloadedBefore, edit)
	if err != nil {
		t.Fatal(err)
	}
	replayed["metadata_revision"] = json.RawMessage(`2`)
	replayedColumns, err := TaskMetadataColumns(reloadedColumns, replayed)
	if err != nil {
		t.Fatal(err)
	}
	if err = reloaded.ApplyDeferredAgentRename(ctx, LiveSessionChange{Expected: reloadedBefore, Candidate: replayed, Columns: replayedColumns}, request.RequestID, request.Subject, 7, true); err == nil {
		t.Fatal("already-applied rename was executed again")
	}
	answer := json.RawMessage(`{"outcome":"completed","result":{"type":"ack"}}`)
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_rename_receipt BEFORE UPDATE ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if outcome := completeStableIngress(ctx, db, liveTestID, session, request, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return answer }); string(outcome) != string(stableIngressPending) {
		t.Fatalf("failed receipt was reported complete: %s", outcome)
	}
	var committedTitle string
	if err = db.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, liveTestID).Scan(&committedTitle); err != nil || committedTitle != "after" {
		t.Fatalf("receipt failure lost committed rename: %q %v", committedTitle, err)
	}
	if err = db.QueryRowContext(ctx, `SELECT applied FROM go_stable_rename_intents WHERE request_id=?`, request.RequestID).Scan(&applied); err != nil || applied != 1 {
		t.Fatalf("receipt failure lost applied marker: %d %v", applied, err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER reject_rename_receipt`); err != nil {
		t.Fatal(err)
	}
	if outcome := completeStableIngress(ctx, db, liveTestID, session, request, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return answer }); string(outcome) != string(answer) {
		t.Fatalf("rename receipt: %s", outcome)
	}
	var title, state string
	if err = db.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, liveTestID).Scan(&title); err != nil || title != "after" {
		t.Fatalf("committed title: %q %v", title, err)
	}
	if err = db.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, liveTestID).Scan(&state); err != nil || state != "active" {
		t.Fatalf("certified rename dirtied the route: %q %v", state, err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER unexpected_rename_recertification AFTER UPDATE ON go_stable_daemon_routes WHEN NEW.state='active' BEGIN UPDATE sessions SET title=title WHERE id=NEW.task_id; END`); err != nil {
		t.Fatal(err)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000008"
	if claimed, outcome := reserveStableIngress(ctx, db, liveTestID, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, row.Namespace, row.RuntimeInstance, "7"); claimed || string(outcome) == "" {
		t.Fatalf("unexpected recertification accepted: %s", outcome)
	}
	var partial int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&partial); err != nil || partial != 0 {
		t.Fatalf("failed recertification left receipt: %d %v", partial, err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER unexpected_rename_recertification`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER unexpected_rename_side_effect AFTER INSERT ON stable_runtime_receipts BEGIN UPDATE sessions SET title=title WHERE id=NEW.session_id; END`); err != nil {
		t.Fatal(err)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000007"
	if claimed, outcome := reserveStableIngress(ctx, db, liveTestID, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, row.Namespace, row.RuntimeInstance, "7"); !claimed {
		t.Fatalf("unexpected-trigger admission: %s", outcome)
	}
	if err = db.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, liveTestID).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("unexpected trigger recertified route: %q %v", state, err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER unexpected_rename_side_effect`); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000009"
	if claimed, outcome := reserveStableIngress(ctx, db, liveTestID, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, row.Namespace, row.RuntimeInstance, "7"); !claimed {
		t.Fatalf("completion test admission: %s", outcome)
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER unexpected_rename_completion AFTER UPDATE ON stable_runtime_receipts BEGIN UPDATE sessions SET title=title WHERE id=NEW.session_id; END`); err != nil {
		t.Fatal(err)
	}
	completionCtx := runtimeipc.WithIngressAuthority(context.Background(), runtimeipc.IngressAuthority{Request: request, Namespace: row.Namespace, Instance: row.RuntimeInstance, Epoch: 7})
	if outcome := completeStableIngress(completionCtx, db, liveTestID, session, request, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return answer }); string(outcome) != string(answer) {
		t.Fatalf("completion after unexpected trigger: %s", outcome)
	}
	if err = db.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, liveTestID).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("unexpected completion trigger recertified route: %q %v", state, err)
	}
}

func TestPreparedRenameCardRejectsDifferentTitle(t *testing.T) {
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000005", Subject: json.RawMessage(`{"type":"agentRenameSelf","title":"intended"}`), DeferredExecution: true, DeferredOwnerEpoch: 7}
	ctx := runtimeipc.WithIngressAuthority(context.Background(), runtimeipc.IngressAuthority{Request: request, Namespace: "host", Instance: "10000000-0000-4000-8000-000000000003", Epoch: 7})
	card := "agent-rename-10000000-0000-4000-8000-000000000010"
	payload := json.RawMessage(`{"requestId":"` + card + `","titleI18n":{"key":"session.agent_rename_request","args":{"title":"different"}}}`)
	if err := (&ManagedStableAttachment{}).PrepareAgentRenameCard(ctx, request.RequestID, card, payload); err == nil || !strings.Contains(err.Error(), "invalid agent rename card") {
		t.Fatalf("mismatched title accepted: %v", err)
	}
}
