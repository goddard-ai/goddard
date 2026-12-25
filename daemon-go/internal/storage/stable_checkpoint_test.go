package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type testAcknowledger func(context.Context, uint64, runtimeipc.EventCursor) error

func (f testAcknowledger) Acknowledge(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
	return f(ctx, epoch, cursor)
}

func commitStableCheckpointTest(ctx context.Context, conn *sql.Conn, row StableLink, sequence uint64, write *ExistingSessionWrite, epoch uint64) error {
	_, err := commitStableCheckpoint(ctx, conn, row, sequence, write, epoch, nil, nil, nil, nil, nil, nil, false)
	return err
}

func TestStableCheckpointRollsBackAndFencesReplacement(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "before", "created_at": 3, "streaming": false}}
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000007", "turn_count": 1, "status": "running", "started_at": 1}}
	value["transcript_blocks"] = []any{map[string]any{"after_message": 1, "turn_id": "00000000-0000-4000-8000-000000000007", "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000009", "kind": "reasoning", "title": "Reasoning", "detail": nil, "failed": false, "complete": false, "reasoning": map[string]any{"content": "thinking", "started_at_ms": 1000, "finished_at_ms": 0}}}}}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	initial, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	skeletonValue, _ := ProjectSession(columns)
	skeletonJSON, _ := json.Marshal(skeletonValue)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(skeletonJSON, &skeleton)
	session, base, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	session["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"after","created_at":3,"streaming":false}]`)
	update, err := PrepareExistingSessionWrite(columns, session, base)
	if err != nil {
		t.Fatal(err)
	}
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	const daemonRuntime = "00000000-0000-4000-8000-000000000010"
	if err = writeStableDaemonRoute(ctx, conn, link, daemonRuntime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, daemonRuntime, 7, true); err != nil {
		t.Fatal(err)
	}
	applying, err := beginStableCheckpointForEpoch(ctx, conn, link, 7)
	if err != nil {
		t.Fatal(err)
	}
	var routeState string
	var pending int
	if err = conn.QueryRowContext(ctx, `SELECT state,checkpoint_pending FROM go_stable_daemon_routes WHERE task_id=?`, link.SessionID).Scan(&routeState, &pending); err != nil || routeState != "active" || pending != 1 {
		t.Fatalf("checkpoint route was not fenced: %q %d %v", routeState, pending, err)
	}
	if runtime, err := LoadActiveDaemonRoute(ctx, conn, link.SessionID); err != nil || runtime != "" {
		t.Fatalf("incomplete checkpoint exposed route: %q %v", runtime, err)
	}
	if count, err := claimStableDaemonRouteEpoch(ctx, conn, link.Namespace, link.RuntimeInstance, 8); err != nil || count != 0 {
		t.Fatalf("incomplete checkpoint claimed route: %d %v", count, err)
	}
	if _, err = conn.ExecContext(ctx, stableHistoricalPendingSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, stableCodexReasoningCursorSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, stableCodexTextCursorSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, stableACPStateSchema); err != nil {
		t.Fatal(err)
	}
	acpState := cloneStableACPState(nil)
	acpState.Tools["child"] = stableACPToolState{Kind: "command", Title: "Echo"}
	acpState.Calls["parent"] = map[string]bool{"child": true}
	const pendingTurn = "00000000-0000-4000-8000-000000000011"
	cursorChanges := map[string]stableCodexReasoningCursor{pendingTurn: {Thread: "thread", NativeTurn: "native", Item: "item", Index: 2}}
	const unassociatedTurn = "00000000-0000-4000-8000-000000000012"
	textChanges := map[string]*stableCodexTextCursor{
		pendingTurn:      {Thread: "thread", NativeTurn: "native", Buffer: "partial", Next: 1},
		unassociatedTurn: {Thread: "thread", NativeTurn: "next-native", Next: 1},
	}
	textObserved := map[string]bool{unassociatedTurn: true}
	if err = recordStableSettledTurns(ctx, conn, link, []StableResourceLifecycleEvent{{Kind: "turnCompleted", TurnID: pendingTurn, Sequence: 1}}); err != nil {
		t.Fatal(err)
	}
	if err = recordStableRuntimeTurnProducts(ctx, conn, link, map[string]string{pendingTurn: "00000000-0000-4000-8000-000000000007"}); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON stable_runtime_links WHEN NEW.applied_seq > OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected checkpoint failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = commitStableCheckpoint(ctx, conn, applying, 3, update, 7, nil, map[string]uint8{pendingTurn: 1}, cursorChanges, textChanges, textObserved, acpState, false); err == nil {
		t.Fatal("checkpoint unexpectedly succeeded")
	}
	var pendingRows int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_historical_reasoning_pending`).Scan(&pendingRows); err != nil || pendingRows != 0 {
		t.Fatalf("failed checkpoint persisted reasoning boundary: %d %v", pendingRows, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_codex_reasoning_cursors`).Scan(&pendingRows); err != nil || pendingRows != 0 {
		t.Fatalf("failed checkpoint persisted Codex cursor: %d %v", pendingRows, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_codex_text_cursors`).Scan(&pendingRows); err != nil || pendingRows != 0 {
		t.Fatalf("failed checkpoint persisted Codex text: %d %v", pendingRows, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_acp_state`).Scan(&pendingRows); err != nil || pendingRows != 0 {
		t.Fatalf("failed checkpoint persisted ACP state: %d %v", pendingRows, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT state,checkpoint_pending FROM go_stable_daemon_routes WHERE task_id=?`, link.SessionID).Scan(&routeState, &pending); err != nil || routeState != "active" || pending != 1 {
		t.Fatalf("failed commit changed route fence: %q %d %v", routeState, pending, err)
	}
	stored, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != applying {
		t.Fatalf("failed checkpoint changed owner: %+v %v", stored, err)
	}
	got, _, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "before") {
		t.Fatalf("failed checkpoint changed transcript: %s %v", got["messages"], err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_checkpoint"); err != nil {
		t.Fatal(err)
	}
	if _, err = commitStableCheckpoint(ctx, conn, applying, 3, update, 7, nil, map[string]uint8{pendingTurn: 1}, cursorChanges, textChanges, textObserved, acpState, false); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, link.SessionID, pendingTurn).Scan(&pendingRows); err != nil || pendingRows != 1 {
		t.Fatalf("checkpoint omitted reasoning boundary: %d %v", pendingRows, err)
	}
	var savedIndex string
	if err = conn.QueryRowContext(ctx, `SELECT section_index FROM go_stable_codex_reasoning_cursors WHERE task_id=? AND turn_id=?`, link.SessionID, pendingTurn).Scan(&savedIndex); err != nil || savedIndex != "2" {
		t.Fatalf("checkpoint omitted Codex cursor: %q %v", savedIndex, err)
	}
	var savedBuffer string
	if err = conn.QueryRowContext(ctx, `SELECT json_extract(cursor_json,'$.buffer') FROM go_stable_codex_text_cursors WHERE task_id=? AND turn_id=?`, link.SessionID, pendingTurn).Scan(&savedBuffer); err != nil || savedBuffer != "partial" {
		t.Fatalf("checkpoint omitted Codex text: %q %v", savedBuffer, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT json_extract(cursor_json,'$.nativeTurn') FROM go_stable_codex_text_cursors WHERE task_id=? AND turn_id=?`, link.SessionID, unassociatedTurn).Scan(&savedBuffer); err != nil || savedBuffer != "next-native" {
		t.Fatalf("checkpoint omitted observed unassociated turn: %q %v", savedBuffer, err)
	}
	storedACP, err := loadStableACPState(ctx, conn, link)
	if err != nil || storedACP == nil || storedACP.Tools["child"].Kind != "command" || !storedACP.Calls["parent"]["child"] {
		t.Fatalf("checkpoint omitted ACP state: %+v %v", storedACP, err)
	}
	if runtime, err := LoadActiveDaemonRoute(ctx, conn, link.SessionID); err != nil || runtime != daemonRuntime {
		t.Fatalf("committed checkpoint did not preserve route: %q %v", runtime, err)
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || stored.Status != "live" || stored.AppliedSeq != 3 {
		t.Fatalf("committed cursor: %+v %v", stored, err)
	}
	got, freshBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("committed transcript: %s %v", got["messages"], err)
	}
	applying, err = beginStableCheckpointForEpoch(ctx, conn, *stored, 7)
	if err != nil {
		t.Fatal(err)
	}
	got["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"obsolete","created_at":3,"streaming":false}]`)
	obsolete, err := PrepareExistingSessionWrite(columns, got, freshBase)
	if err != nil {
		t.Fatal(err)
	}
	replacement := link
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000006"
	if err = SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 4, obsolete); err == nil {
		t.Fatal("replaced owner wrote checkpoint")
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != replacement {
		t.Fatalf("replacement changed: %+v %v", stored, err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("obsolete owner changed transcript: %s %v", got["messages"], err)
	}
	page := runtimeipc.EventPage{HighWater: 2, RetainedFloor: 1, Events: []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":1,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":" more"}}}}`), json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":2,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"actual streamed text"}}}}`)}}
	published := false
	host := testAcknowledger(func(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
		persisted, e := LoadStableLink(ctx, conn, link.SessionID)
		if e != nil || persisted == nil || persisted.AppliedSeq != 2 || persisted.Status != "live" || !published || cursor.Applied != 2 || epoch != 7 {
			t.Fatalf("ack before commit and publication: %+v %+v %v", persisted, cursor, e)
		}
		return errors.New("lost acknowledgement")
	})
	result, err := ApplyStablePage(ctx, conn, host, 7, replacement, page, func(events []json.RawMessage) (*ExistingSessionWrite, error) {
		if len(events) != 2 {
			t.Fatal("projector did not receive page")
		}
		projectedColumns, projected, _, err := ProjectStablePage(columns, got, events, 5, 5000, func() (string, error) {
			return "00000000-0000-4000-8000-000000000008", nil
		}, StableProjectionState{})
		if err != nil {
			return nil, err
		}
		return PrepareExistingSessionWrite(projectedColumns, projected, freshBase)
	}, func() { published = true })
	if err != nil || !result.Committed || result.Sequence != 2 || result.AckErr == nil || !published {
		t.Fatalf("lost acknowledgement must retain committed result: %+v %v", result, err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "actual streamed text") {
		t.Fatalf("page transcript was not committed: %s %v", got["messages"], err)
	}
	if !strings.Contains(string(got["transcript_blocks"]), `"content":"thinking more"`) || !strings.Contains(string(got["transcript_blocks"]), `"finished_at_ms":5000`) || !strings.Contains(string(got["transcript_blocks"]), `"complete":true`) {
		t.Fatalf("reasoning did not close in stored transcript: %s", got["transcript_blocks"])
	}
	current, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil {
		t.Fatal(err)
	}
	page.HighWater = 3
	page.Events = []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":3,"event":{"kind":"sessionLive"}}`)}
	_, err = ApplyStablePage(ctx, conn, host, 7, *current, page, func([]json.RawMessage) (*ExistingSessionWrite, error) {
		return nil, errors.New("projection failed")
	}, func() { t.Fatal("published failed projection") })
	if err == nil {
		t.Fatal("failed projection succeeded")
	}
	current, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || current.Status != "applying" || current.AppliedSeq != 2 {
		t.Fatalf("failed projection did not retain fence: %+v %v", current, err)
	}
}

func TestStableReplacedOwnerCannotCommitOrRestart(t *testing.T) {
	ctx := context.Background()
	db, conn, live := persistedTasks(t, persistedTask)
	skeleton, err := live.Get(persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	session, cols, base, err := loadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	old := StableLink{SessionID: persistedTask, Namespace: "goddard", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live", UpdatedAt: 1}
	if err := SaveStableLink(ctx, conn, old); err != nil {
		t.Fatal(err)
	}
	applying, err := BeginStableCheckpoint(ctx, conn, old)
	if err != nil {
		t.Fatal(err)
	}
	replacement := old
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000006"
	replacement.RuntimeInstance = "00000000-0000-4000-8000-000000000007"
	if err := SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	var messages []json.RawMessage
	if err := json.Unmarshal(session["messages"], &messages); err != nil || len(messages) != 2 {
		t.Fatalf("original messages: %v", err)
	}
	original := string(session["messages"])
	messages = append(messages, json.RawMessage(`{"id":"00000000-0000-4000-8000-000000000008","role":"assistant","content":"obsolete projection","created_at":5,"streaming":false}`))
	session["messages"], _ = json.Marshal(messages)
	stale, err := PrepareExistingSessionWrite(cols, session, base)
	if err != nil {
		t.Fatal(err)
	}
	if err := CommitStableCheckpoint(ctx, conn, applying, 3, stale); err == nil || !strings.Contains(err.Error(), "owner or cursor changed") {
		t.Fatalf("obsolete commit: %v", err)
	}
	if _, err := BeginStableCheckpoint(ctx, conn, old); err == nil || !strings.Contains(err.Error(), "owner or cursor changed") {
		t.Fatalf("obsolete restart: %v", err)
	}
	reopened := persistedCatalog(t, db)
	stored, err := reopened.StableLinkForSession(ctx, persistedTask)
	if err != nil || stored == nil || *stored != replacement {
		t.Fatalf("stored owner %+v: %v", stored, err)
	}
	restored, err := reopened.Hydrate(ctx, persistedTask)
	if err != nil || string(restored["messages"]) != original {
		t.Fatalf("restored messages %s: %v", restored["messages"], err)
	}
}

func TestStableRetiredProofBeforeSwitch(t *testing.T) {
	ctx := context.Background()
	_, conn, live := persistedTasks(t, persistedTask)
	before, cols, err := live.BeginSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	change, err := PrepareProviderSwitch(before, cols, ProviderSwitch{
		Source: "codex", Messages: 2, Configuration: json.RawMessage(`{"provider":"claude","options":{"mode":"ask","model":"new"}}`),
		Handoff: "earlier history", NoticeID: "00000000-0000-4000-8000-000000000019", NoticeText: func(from, to string, restarted bool) string { return from + " to " + to }, Now: 10,
	})
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: persistedTask, RuntimeSessionID: persistedPeer, RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, AppliedSeq: 7, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	submission := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000005", ProductTurnID: "00000000-0000-4000-8000-000000000006", DeliveryID: "00000000-0000-4000-8000-000000000007", RuntimeTurnID: "00000000-0000-4000-8000-000000000008", PermitCommandID: "00000000-0000-4000-8000-000000000009", SubmitCommandID: "00000000-0000-4000-8000-000000000010"}
	if err := insertStableSubmissionIntent(ctx, conn, row, submission); err != nil {
		t.Fatal(err)
	}
	receipt := runtimeipc.CommandReceipt{CommandID: submission.SubmitCommandID, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":7}`)}
	if err := recordStableSubmissionReceipt(ctx, conn, row.SessionID, submission.SubmitCommandID, receipt); err != nil {
		t.Fatal(err)
	}
	const stop = "00000000-0000-4000-8000-000000000020"
	if err := insertSwitchStop(ctx, conn, row, stop); err != nil {
		t.Fatal(err)
	}
	if err := retireStableCheckpoint(ctx, conn, row, stop); err != nil {
		t.Fatal(err)
	}
	exec := func(query string, args ...any) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, query, args...); err != nil {
			t.Fatal(err)
		}
	}
	blocked := func(reason string) {
		t.Helper()
		if err := live.CommitProviderSwitch(ctx, change); err == nil || !strings.Contains(err.Error(), reason) {
			t.Fatalf("want %q, got %v", reason, err)
		}
	}
	const pending = "runtime work requires reconciliation"
	// Keep the actual retirement record for the positive case. Simulate a
	// database that predates retirement records before varying its fields.
	exec("ALTER TABLE go_stable_retired_checkpoints RENAME TO saved_checkpoints")
	blocked(pending)
	exec("ALTER TABLE saved_checkpoints RENAME TO go_stable_retired_checkpoints")
	exec("UPDATE go_stable_retired_checkpoints SET applied_seq=6")
	blocked(pending)
	exec("UPDATE go_stable_retired_checkpoints SET applied_seq=7,generation=2")
	blocked(pending)
	exec("UPDATE go_stable_retired_checkpoints SET generation=1")
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, nil); err != nil {
		t.Fatalf("matching generation and sequence should settle the receipt: %v", err)
	}
	exec("INSERT INTO go_stable_switch_stops(task_id,command_id,runtime_instance,runtime_session_id,generation) VALUES (?,?,?,?,1)", persistedTask, stop, row.RuntimeInstance, row.RuntimeSessionID)
	blocked("provider stop requires reconciliation")
	exec("DELETE FROM go_stable_switch_stops")
	var terminal string
	if err := conn.QueryRowContext(ctx, "SELECT receipt_json FROM go_stable_submission_intents").Scan(&terminal); err != nil {
		t.Fatal(err)
	}
	exec(`UPDATE go_stable_submission_intents SET receipt_json=json_set(receipt_json,'$.disposition',json('{"state":"providerAccepted"}'))`)
	blocked(pending)
	exec("UPDATE go_stable_submission_intents SET receipt_json=?", terminal)
	if err := live.CommitProviderSwitch(ctx, change); err != nil {
		t.Fatalf("matching retired checkpoint: %v", err)
	}
}

func TestRetireStoppedHostHoldIsAtomic(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	submission := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000005", SubmitCommandID: "00000000-0000-4000-8000-000000000006", PermitCommandID: "00000000-0000-4000-8000-000000000007"}
	if err := insertStableSubmissionIntent(ctx, conn, row, submission); err != nil {
		t.Fatal(err)
	}
	receipt := runtimeipc.CommandReceipt{CommandID: submission.SubmitCommandID, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"refused"}}`)}
	if err := recordStableSubmissionReceipt(ctx, conn, row.SessionID, submission.SubmitCommandID, receipt); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, stableStoppedHostHoldSchema); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_stopped_host_holds VALUES(?,?,?,?,?)`, submission.SubmitCommandID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation); err != nil {
		t.Fatal(err)
	}
	const stop = "00000000-0000-4000-8000-000000000008"
	if err := insertSwitchStop(ctx, conn, row, stop); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_hold_clear BEFORE DELETE ON go_stable_stopped_host_holds BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err := retireStableCheckpoint(ctx, conn, row, stop); err == nil {
		t.Fatal("retirement survived failed hold-fence removal")
	}
	link, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil || link == nil || *link != row {
		t.Fatalf("failed retirement changed runtime link: %+v %v", link, err)
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err == nil {
		t.Fatal("failed retirement lost stop intent")
	}
	if held, err := hasStoppedHostHolds(ctx, conn, row.SessionID); err != nil || !held {
		t.Fatalf("failed retirement lost hold fence: %v %v", held, err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_hold_clear`); err != nil {
		t.Fatal(err)
	}
	if err := retireStableCheckpoint(ctx, conn, row, stop); err != nil {
		t.Fatal(err)
	}
	if link, err := LoadStableLink(ctx, conn, row.SessionID); err != nil || link != nil {
		t.Fatalf("successful retirement retained link: %+v %v", link, err)
	}
	if held, err := hasStoppedHostHolds(ctx, conn, row.SessionID); err != nil || held {
		t.Fatalf("successful retirement retained fence: %v %v", held, err)
	}
	intent, err := LoadStableSubmissionIntent(ctx, conn, row.SessionID, submission.SubmitCommandID)
	if err != nil || intent == nil || intent.Receipt == nil || string(intent.Receipt.Disposition) != string(receipt.Disposition) {
		t.Fatalf("retirement changed original receipt: %+v %v", intent, err)
	}
}

func TestStableCheckpointDoesNotRecertifyInterleavedReceipt(t *testing.T) {
	ctx := context.Background()
	db, conn, live := persistedTasks(t, persistedTask)
	skeleton, err := live.Get(persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	session, baseline, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	write, err := PrepareExistingSessionWrite(taskColumns(persistedTask), session, baseline)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: persistedTask, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live"}
	const runtime = "00000000-0000-4000-8000-000000000006"
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	applying, err := beginStableCheckpointForEpoch(ctx, conn, row, 7)
	if err != nil {
		t.Fatal(err)
	}
	other, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = other.ExecContext(ctx, `INSERT INTO stable_runtime_receipts(request_id,session_id,generation,class,outcome,recorded_at) VALUES(?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000007", persistedTask, 1, "cli", `{}`, 1); err != nil {
		t.Fatal(err)
	}
	_ = other.Close()
	if err := commitStableCheckpointTest(ctx, conn, applying, 1, write, 7); err != nil {
		t.Fatalf("valid checkpoint failed: %v", err)
	}
	var state string
	if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, persistedTask).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("interleaved receipt was recertified: %q %v", state, err)
	}
	if got, err := LoadActiveDaemonRoute(ctx, conn, persistedTask); err != nil || got != "" {
		t.Fatalf("dirty route became recoverable: %q %v", got, err)
	}
}

func TestStableCheckpointDoesNotTrustMissingWriteFence(t *testing.T) {
	ctx := context.Background()
	_, conn, live := persistedTasks(t, persistedTask)
	skeleton, err := live.Get(persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	session, baseline, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	write, err := PrepareExistingSessionWrite(taskColumns(persistedTask), session, baseline)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: persistedTask, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, "00000000-0000-4000-8000-000000000006", 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, "00000000-0000-4000-8000-000000000006", 7, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_stable_runtime_links_update`); err != nil {
		t.Fatal(err)
	}
	applying, err := beginStableCheckpointForEpoch(ctx, conn, row, 7)
	if err != nil {
		t.Fatal(err)
	}
	if err := commitStableCheckpointTest(ctx, conn, applying, 1, write, 7); err != nil {
		t.Fatal(err)
	}
	var state string
	if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, persistedTask).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("missing fence retained route: %q %v", state, err)
	}
}

func TestStableCheckpointStaleEpochCannotRecertifyRoute(t *testing.T) {
	for _, epoch := range []uint64{0, 7} {
		t.Run(fmt.Sprintf("epoch_%d", epoch), func(t *testing.T) {
			ctx := context.Background()
			_, conn, live := persistedTasks(t, persistedTask)
			skeleton, err := live.Get(persistedTask)
			if err != nil {
				t.Fatal(err)
			}
			session, baseline, err := LoadSessionForUpdate(ctx, conn, skeleton)
			if err != nil {
				t.Fatal(err)
			}
			write, err := PrepareExistingSessionWrite(taskColumns(persistedTask), session, baseline)
			if err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: persistedTask, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live"}
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, "00000000-0000-4000-8000-000000000006", 8, false); err != nil {
				t.Fatal(err)
			}
			if err := writeStableDaemonRoute(ctx, conn, row, "00000000-0000-4000-8000-000000000006", 8, true); err != nil {
				t.Fatal(err)
			}
			applying, err := beginStableCheckpointForEpoch(ctx, conn, row, epoch)
			if err != nil {
				t.Fatal(err)
			}
			if err := commitStableCheckpointTest(ctx, conn, applying, 1, write, epoch); err != nil {
				t.Fatal(err)
			}
			var state string
			if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, persistedTask).Scan(&state); err != nil || state != "dirty" {
				t.Fatalf("stale epoch recertified route: %q %v", state, err)
			}
		})
	}
}
