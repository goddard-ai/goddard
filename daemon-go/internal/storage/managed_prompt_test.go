package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type orderedPromptOwner struct {
	notified         *bool
	actions          []string
	fail             bool
	started, release chan struct{}
}

func (*orderedPromptOwner) Grant() runtimeipc.ControlGrant { return runtimeipc.ControlGrant{Epoch: 7} }

func (c *orderedPromptOwner) Execute(_ context.Context, id string, _ *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	if !*c.notified {
		return runtimeipc.CommandReceipt{}, errors.New("provider contacted before notification")
	}
	var v struct {
		Op string `json:"op"`
	}
	if json.Unmarshal(action, &v) != nil {
		return runtimeipc.CommandReceipt{}, errors.New("bad action")
	}
	c.actions = append(c.actions, v.Op)
	if c.started != nil && v.Op == "permitDispatch" {
		close(c.started)
		<-c.release
	}
	if c.fail {
		return runtimeipc.CommandReceipt{}, errors.New("lost host response")
	}
	if v.Op == "permitDispatch" {
		return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"}}`)}, nil
	}
	return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, nil
}

func TestManagedPromptPersistsAndNotifiesBeforeHost(t *testing.T) {
	for _, scenario := range []string{"composer", "delivered", "agent queue", "agent queue uncertain", "agent queue cancelled", "agent queue stopped", "configured stopped", "nonblocking gate", "resume", "stop", "gate denied", "stop during notification", "mode changed", "uncertain", "preexisting dirty", "stale epoch", "missing fence"} {
		t.Run(scenario, func(t *testing.T) { runManagedPromptTransaction(t, scenario) })
	}
}

func runManagedPromptTransaction(t *testing.T, scenario string) {
	t.Helper()
	ctx := context.Background()
	db, err := sql.Open("sqlite3", filepath.Join(t.TempDir(), "app.db")+"?_busy_timeout=5000&_journal_mode=WAL&_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 1}
	cols.BossManaged = scenario == "composer"
	value, err := ProjectSession(cols)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "earlier", "created_at": 1, "streaming": false}}
	const senderID = "00000000-0000-4000-8000-000000000015"
	const laterPromptID = "00000000-0000-4000-8000-000000000016"
	if strings.HasPrefix(scenario, "agent queue") {
		value["queued_messages"] = []any{
			map[string]any{"id": "00000000-0000-4000-8000-000000000017", "content": "user follow-up", "created_at": 2},
			map[string]any{"id": "00000000-0000-4000-8000-000000000007", "content": "new prompt", "created_at": 3, "source": map[string]any{"agent": map[string]any{"sentBy": senderID}}},
			map[string]any{"id": laterPromptID, "content": "later agent prompt", "created_at": 4, "source": map[string]any{"agent": map[string]any{"sentBy": senderID}}},
		}
	}
	raw, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(raw, &fields)
	write, err := PrepareIndexedNewSessionWrite(cols, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if strings.HasPrefix(scenario, "agent queue") {
		sender := SessionColumns{ID: senderID, ProjectID: cols.ProjectID, Title: "Old title", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, SideChatOf: &cols.ID}
		projected, err := ProjectSession(sender)
		if err != nil {
			t.Fatal(err)
		}
		delete(projected, "detail_loaded")
		encoded, _ := json.Marshal(projected)
		var senderFields sessionFields
		if err = json.Unmarshal(encoded, &senderFields); err != nil {
			t.Fatal(err)
		}
		senderWrite, err := PrepareIndexedNewSessionWrite(sender, senderFields)
		if err != nil {
			t.Fatal(err)
		}
		if err = senderWrite.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: cols.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	const daemonRuntime = "00000000-0000-4000-8000-000000000014"
	routeEpoch := uint64(7)
	if scenario == "stale epoch" {
		routeEpoch = 8
	}
	if err = writeStableDaemonRoute(ctx, conn, row, daemonRuntime, routeEpoch, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, daemonRuntime, routeEpoch, true); err != nil {
		t.Fatal(err)
	}
	projection, _ := ProjectSession(cols)
	raw, _ = json.Marshal(projection)
	fields = nil
	_ = json.Unmarshal(raw, &fields)
	live := NewLiveSessions(db)
	if err = live.Put(fields); err != nil {
		t.Fatal(err)
	}
	if strings.HasPrefix(scenario, "agent queue") {
		sender := SessionColumns{ID: senderID, ProjectID: cols.ProjectID, Title: "Old title", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, SideChatOf: &cols.ID}
		projected, err := ProjectSession(sender)
		if err != nil {
			t.Fatal(err)
		}
		encoded, _ := json.Marshal(projected)
		var senderFields sessionFields
		if err = json.Unmarshal(encoded, &senderFields); err != nil {
			t.Fatal(err)
		}
		if err = live.Put(senderFields); err != nil {
			t.Fatal(err)
		}
	}
	attachment := &StableAttachment{live: live, row: row}
	notified := false
	owner := &orderedPromptOwner{notified: &notified}
	manager := NewStableRuntimeManager(live, nil)
	managed := &ManagedStableAttachment{manager: manager, taskID: cols.ID, attachment: attachment, owner: owner}
	manager.attachments[cols.ID] = managed
	prompt := SubmittedPrompt{Message: "new prompt", TurnID: "00000000-0000-4000-8000-000000000006", MessageID: "00000000-0000-4000-8000-000000000007"}
	if strings.HasPrefix(scenario, "agent queue") {
		prompt.SentByTask = new(string)
		*prompt.SentByTask = senderID
	}
	delivery := StableSubmission{MessageID: prompt.MessageID, ProductTurnID: prompt.TurnID, DeliveryID: "00000000-0000-4000-8000-000000000008", RuntimeTurnID: "00000000-0000-4000-8000-000000000009", PermitCommandID: "00000000-0000-4000-8000-000000000010", SubmitCommandID: "00000000-0000-4000-8000-000000000011", Input: "provider input", RuntimeMode: "autoAcceptEdits"}
	notify := func() {
		var content string
		if err := conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&content); err != nil || content != "new prompt" {
			t.Fatalf("notification before persistence: %q %v", content, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		expectedDelivery := delivery
		if strings.HasPrefix(scenario, "agent queue") {
			expectedDelivery.Input = "The message below is from your side chat \"Renamed task\" (task id " + senderID + "), sent through `goddard-agent` on the user's behalf — the user can see this exchange. To send a message back, run `goddard-agent prompt " + senderID + " --text '<reply>'`.\n\nnew prompt"
		}
		if err != nil || intent == nil || intent.State != "attempting" || intent.Phase != "prepared" || intent.Receipt != nil || intent.Submission != expectedDelivery {
			t.Fatalf("notification before durable intent: %+v %v", intent, err)
		}
		if len(owner.actions) != 0 {
			t.Fatal("host contacted before notification")
		}
		expectedRoute := daemonRuntime
		if scenario == "preexisting dirty" || scenario == "stale epoch" || scenario == "missing fence" {
			expectedRoute = ""
		}
		if got, err := LoadActiveDaemonRoute(ctx, conn, cols.ID); err != nil || got != expectedRoute {
			t.Fatalf("prompt route: %q, want %q: %v", got, expectedRoute, err)
		}
		notified = true
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "ask", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("stale runtime mode was accepted")
	}
	if _, err = conn.ExecContext(ctx, stableIntentSchema); err != nil {
		t.Fatal(err)
	}
	if scenario == "composer" {
		delivery.Input = prompt.Message
		denied := errors.New("reject receipt")
		if _, err := managed.EnqueueComposerPrompt(ctx, prompt.MessageID, prompt.Message, EmployeeInput{}, 3, func(context.Context, *sql.Conn) error { return denied }); !errors.Is(err, denied) {
			t.Fatalf("expected rollback: %v", err)
		}
		if queue, err := live.AgentQueuedMessages(cols.ID); err != nil || len(queue) != 0 {
			t.Fatalf("leaked queue %s %v", queue, err)
		}
		queue, err := managed.EnqueueComposerPrompt(ctx, prompt.MessageID, prompt.Message, EmployeeInput{}, 3, func(context.Context, *sql.Conn) error { return nil })
		if err != nil || len(queue) != 1 || !strings.Contains(string(queue[0]), `"sentBy":null`) {
			t.Fatalf("enqueue: %s %v", queue, err)
		}
		ids := []string{prompt.TurnID, delivery.DeliveryID, delivery.RuntimeTurnID, delivery.PermitCommandID, delivery.SubmitCommandID}
		committed, err := managed.DrainBossQueueOnce(ctx, 5, 5000, func() (string, error) { id := ids[0]; ids = ids[1:]; return id, nil }, func(SubmittedPrompt) { t.Fatal("stale persona notified") },
			func(context.Context, *sql.Conn, string, string, string, *string) (bool, error) { return true, nil },
			func(context.Context, string, SubmittedPrompt) (*ReportAuthorization, func(), error) {
				t.Fatal("composer used report authority")
				return nil, nil, nil
			},
			func(context.Context, string) (string, func(context.Context, *sql.Conn) error, error) {
				return "stale prefix", func(context.Context, *sql.Conn) error { return ErrAgentQueueRetry }, nil
			}, nil)
		if committed || !errors.Is(err, ErrAgentQueueRetry) || len(owner.actions) != 0 {
			t.Fatalf("stale roster committed: %v %v", committed, err)
		}
		if queue, err = live.AgentQueuedMessages(cols.ID); err != nil || len(queue) != 1 {
			t.Fatal("stale roster consumed prompt", err)
		}
		drain := func(allowed bool) bool {
			ids := []string{prompt.TurnID, delivery.DeliveryID, delivery.RuntimeTurnID, delivery.PermitCommandID, delivery.SubmitCommandID}
			committed, err := managed.DrainComposerQueueOnce(ctx, 5, 5000, func() (string, error) { id := ids[0]; ids = ids[1:]; return id, nil }, func(msg SubmittedPrompt) {
				if msg.SentByTask != nil {
					t.Fatal("unexpected sender")
				}
				notify()
			}, func(_ context.Context, _ *sql.Conn, task, id, text string, sender *string) (bool, error) {
				if sender != nil || task != cols.ID || id != prompt.MessageID || text != prompt.Message {
					t.Fatal("wrong receipt identity")
				}
				return allowed, nil
			})
			if err != nil {
				t.Fatal(err)
			}
			return committed
		}
		if drain(false) || notified || len(owner.actions) != 0 {
			t.Fatal("delivered without authority")
		}
		if !drain(true) || !notified || drain(true) || len(owner.actions) != 2 {
			t.Fatalf("wrong host actions %v", owner.actions)
		}
		return
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_intent BEFORE INSERT ON go_stable_submission_intents BEGIN SELECT RAISE(ABORT,'intent failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("failed intent notified or contacted host")
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("failed intent left prompt: count=%d err=%v", count, err)
	}
	if intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID); err != nil || intent != nil {
		t.Fatalf("failed transaction left intent: %+v %v", intent, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_intent`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_prompt BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("failed save notified or contacted host")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_prompt`); err != nil {
		t.Fatal(err)
	}
	if got, err := LoadActiveDaemonRoute(ctx, conn, cols.ID); err != nil || got != daemonRuntime {
		t.Fatalf("failed prompt changed route: %q %v", got, err)
	}
	if strings.HasPrefix(scenario, "agent queue") {
		for _, tc := range []struct {
			name string
			set  func(bool)
		}{
			{"unacknowledged events", func(on bool) { attachment.needsAck = on }},
			{"active host turn", func(on bool) {
				if on {
					attachment.gate.active = "active"
				} else {
					attachment.gate.active = ""
				}
			}},
			{"inherited host turn", func(on bool) {
				if on {
					attachment.gate.inherited = map[string]struct{}{"old": {}}
				} else {
					attachment.gate.inherited = nil
				}
			}},
			{"cancelling host turn", func(on bool) {
				if on {
					attachment.gate.cancelling = map[string]struct{}{"old": {}}
				} else {
					attachment.gate.cancelling = nil
				}
			}},
			{"pending release", func(on bool) { attachment.gate.releasePending = on }},
			{"local hold", func(on bool) { managed.localHold = on }},
			{"provider switch", func(on bool) { managed.switchStopConfirmed = on }},
		} {
			tc.set(true)
			_, waitErr := managed.submitAgentQueuedPrompt(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify)
			tc.set(false)
			if !errors.Is(waitErr, errAgentPromptNotReady) || notified || len(owner.actions) != 0 {
				t.Fatalf("%s did not defer queue: %v", tc.name, waitErr)
			}
		}
		later := prompt
		later.MessageID, later.Message = laterPromptID, "later agent prompt"
		laterDelivery := delivery
		laterDelivery.MessageID = laterPromptID
		if _, err = managed.submitAgentQueuedPrompt(ctx, later, laterDelivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified {
			t.Fatal("later queued agent prompt was delivered first")
		}
		wrong := prompt
		wrong.Message = "changed"
		if _, err = managed.submitAgentQueuedPrompt(ctx, wrong, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified {
			t.Fatal("changed queued content was delivered")
		}
		wrong = prompt
		otherSender := "00000000-0000-4000-8000-000000000018"
		wrong.SentByTask = &otherSender
		if _, err = managed.submitAgentQueuedPrompt(ctx, wrong, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified {
			t.Fatal("changed queued sender was delivered")
		}
		if committed, err := managed.DrainAgentQueueOnce(ctx, 5, 5000, func() (string, error) { return prompt.MessageID, nil }, func(SubmittedPrompt) { t.Fatal("invalid identity notified") }); err == nil || committed {
			t.Fatal("queue identity was reused for a delivery")
		}
		if scenario == "agent queue stopped" {
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_idle_stop BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT,'stop write failure'); END`); err != nil {
				t.Fatal(err)
			}
			if _, err = managed.StopCurrent(ctx, "", 5, StopLabels{}, nil); err == nil || !manager.agentUserStops[cols.ID] {
				t.Fatalf("failed idle Stop did not hold the queue: %v", err)
			}
			if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_idle_stop`); err != nil {
				t.Fatal(err)
			}
			if _, err = managed.StopCurrent(ctx, "", 5, StopLabels{}, nil); err != nil {
				t.Fatal(err)
			}
			replacement := &ManagedStableAttachment{manager: manager, taskID: cols.ID, attachment: attachment, owner: owner}
			manager.attachments[cols.ID] = replacement
			if _, err = managed.StopCurrent(ctx, "", 5, StopLabels{}, nil); err == nil {
				t.Fatal("replaced owner accepted Stop")
			}
			if _, err = replacement.submitAgentQueuedPrompt(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); !errors.Is(err, errAgentPromptNotReady) || notified {
				t.Fatalf("idle Stop did not survive replacement: %v", err)
			}
			userPrompt := prompt
			userPrompt.MessageID = "00000000-0000-4000-8000-000000000019"
			userPrompt.Message, userPrompt.SentByTask = "resume", nil
			userDelivery := delivery
			userDelivery.MessageID = userPrompt.MessageID
			if _, err = replacement.SubmitPromptAndNotify(ctx, userPrompt, userDelivery, "autoAcceptEdits", 6, 6000, func() { notified = true }); err != nil || !notified || manager.agentUserStops[cols.ID] {
				t.Fatalf("user prompt did not release Stop hold: %v", err)
			}
			manager.agentUserStops[cols.ID] = true
			if err = replacement.ResumeAgentQueueAfterUserSteer(); err != nil || manager.agentUserStops[cols.ID] {
				t.Fatalf("user steer did not release Stop hold: %v", err)
			}
			return
		}
		if scenario == "agent queue cancelled" {
			ids := []string{prompt.TurnID, delivery.DeliveryID, delivery.RuntimeTurnID, delivery.PermitCommandID, delivery.SubmitCommandID}
			index := 0
			committed, err := managed.DrainAgentQueueOnce(ctx, 5, 5000, func() (string, error) {
				if index == 0 {
					if _, e := live.CancelAgentQueuedPrompt(ctx, cols.ID, prompt.MessageID, 5); e != nil {
						return "", e
					}
				}
				id := ids[index]
				index++
				return id, nil
			}, func(SubmittedPrompt) { t.Fatal("cancelled message was notified") })
			if !errors.Is(err, ErrAgentQueueRetry) || committed || len(owner.actions) != 0 {
				t.Fatalf("cancelled message was dispatched: %v", err)
			}
			visible, err := live.Get(cols.ID)
			if err != nil || strings.Contains(string(visible["queued_messages"]), prompt.MessageID) || !strings.Contains(string(visible["queued_messages"]), laterPromptID) || strings.Contains(string(visible["messages"]), `"content":"new prompt"`) {
				t.Fatalf("cancellation lost queue state: %v", err)
			}
			return
		}
		if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_agent_intent BEFORE INSERT ON go_stable_submission_intents BEGIN SELECT RAISE(ABORT,'agent intent failure'); END`); err != nil {
			t.Fatal(err)
		}
		if _, err = managed.submitAgentQueuedPrompt(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified {
			t.Fatal("failed agent intent notified or dispatched")
		}
		visible, err := live.Get(cols.ID)
		if err != nil || !strings.Contains(string(visible["queued_messages"]), prompt.MessageID) || strings.Contains(string(visible["messages"]), `"content":"new prompt"`) {
			t.Fatalf("failed agent intent lost queue: %v", err)
		}
		if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_agent_intent`); err != nil {
			t.Fatal(err)
		}
		evidence := live.agentPromptSender(senderID)
		sender, senderColumns, err := live.BeginSessionUpdate(ctx, senderID)
		if err != nil {
			t.Fatal(err)
		}
		renamed := cloneSession(sender)
		renamed["title"] = json.RawMessage(`"Renamed\n  task"`)
		renamedColumns, err := TaskMetadataColumns(senderColumns, renamed)
		if err != nil {
			t.Fatal(err)
		}
		if err = live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: sender, Candidate: renamed, Columns: renamedColumns}}); err != nil {
			t.Fatal(err)
		}
		targetSnapshot, targetColumns, err := live.BeginSessionUpdate(ctx, cols.ID)
		if err != nil {
			t.Fatal(err)
		}
		stale := LiveSessionChange{Expected: targetSnapshot, Candidate: cloneSession(targetSnapshot), Columns: targetColumns, agentPromptSender: &evidence}
		if err = live.ApplySessionUpdates(ctx, []LiveSessionChange{stale}); !errors.Is(err, ErrSessionWriteConflict) {
			t.Fatalf("stale sender attribution was accepted: %v", err)
		}
		currentEvidence := live.agentPromptSender(senderID)
		stale.agentPromptSender = &currentEvidence
		rollback := errors.New("rollback reservation test")
		if err = live.applySessionChanges(ctx, []LiveSessionChange{stale}, nil, func(context.Context, *sql.Conn) error {
			changed := cloneSession(renamed)
			changed["title"] = json.RawMessage(`"concurrent rename"`)
			columns, e := TaskMetadataColumns(renamedColumns, changed)
			if e != nil {
				return e
			}
			if e = live.StageSessionUpdate(renamed, changed, columns); !errors.Is(e, ErrSessionWriteConflict) {
				return errors.New("sender was not reserved during attribution commit")
			}
			return rollback
		}); !errors.Is(err, rollback) {
			t.Fatalf("sender reservation: %v", err)
		}
		owner.fail = scenario == "agent queue uncertain"
		ids := []string{prompt.TurnID, delivery.DeliveryID, delivery.RuntimeTurnID, delivery.PermitCommandID, delivery.SubmitCommandID}
		index := 0
		committed, err := managed.DrainAgentQueueOnce(ctx, 5, 5000, func() (string, error) {
			if index == len(ids) {
				return "", errors.New("unexpected identity request")
			}
			id := ids[index]
			index++
			return id, nil
		}, func(selected SubmittedPrompt) {
			if selected.MessageID != prompt.MessageID || selected.Message != prompt.Message || selected.SentByTask == nil || *selected.SentByTask != senderID {
				t.Fatal("drainer selected the wrong message")
			}
			notify()
		})
		if (err != nil) != owner.fail || !notified || !committed {
			t.Fatalf("agent queue delivery: %v", err)
		}
		visible, err = live.Get(cols.ID)
		if err != nil || strings.Contains(string(visible["queued_messages"]), prompt.MessageID) || !strings.Contains(string(visible["queued_messages"]), laterPromptID) || !strings.Contains(string(visible["messages"]), `"sent_by_task":"`+senderID+`"`) {
			t.Fatalf("agent queue submission lost state: %v", err)
		}
		if _, err = managed.submitAgentQueuedPrompt(ctx, prompt, delivery, "autoAcceptEdits", 6, 6000, notify); err == nil {
			t.Fatal("consumed agent prompt was delivered twice")
		}
		if !owner.fail {
			nextIDs := []string{"00000000-0000-4000-8000-000000000020", "00000000-0000-4000-8000-000000000021", "00000000-0000-4000-8000-000000000022", "00000000-0000-4000-8000-000000000023", "00000000-0000-4000-8000-000000000024"}
			index := 0
			committed, err := managed.DrainAgentQueueOnce(ctx, 6, 6000, func() (string, error) { id := nextIDs[index]; index++; return id, nil }, func(SubmittedPrompt) { t.Fatal("active turn dispatched another prompt") })
			if err != nil || committed {
				t.Fatalf("active turn did not defer next agent prompt: %v", err)
			}
		}
		if owner.fail {
			intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
			if err != nil || intent == nil || !stableIntentAmbiguous(*intent) {
				t.Fatalf("uncertain delivery lost its recovery intent: %+v %v", intent, err)
			}
		}
		return
	}
	if scenario == "preexisting dirty" {
		if _, err = conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, cols.ID); err != nil {
			t.Fatal(err)
		}
	}
	if scenario == "missing fence" {
		if _, err = conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_messages_insert`); err != nil {
			t.Fatal(err)
		}
	}
	if scenario == "configured stopped" {
		configID := "00000000-0000-4000-8000-000000000013"
		action := json.RawMessage(`{"op":"reconfigure","revision":1,"target":{"provider":"devin","model":"new","options":null}}`)
		if err = insertStableConfigIntent(ctx, conn, row, configID, 1, action); err != nil {
			t.Fatal(err)
		}
		config := json.RawMessage(`{"provider":"devin","options":{"mode":"autoAcceptEdits","model":"new"}}`)
		_, err = managed.SubmitConfiguredPromptAndEnqueue(ctx, prompt, delivery, "", config, true, 5, 5000, func() { notified = true }, nil)
		if err != nil || !notified || len(owner.actions) != 0 {
			t.Fatalf("stopped configured prompt: notified=%v calls=%v err=%v", notified, owner.actions, err)
		}
		if got, err := LoadActiveDaemonRoute(ctx, conn, cols.ID); err != nil || got != daemonRuntime {
			t.Fatalf("stopped prompt lost route: %q %v", got, err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&count); err != nil || count != 1 {
			t.Fatalf("stopped prompt persistence: %d %v", count, err)
		}
		if intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID); err != nil || intent != nil {
			t.Fatalf("stopped prompt created delivery intent: %+v %v", intent, err)
		}
		return
	}
	if scenario == "nonblocking gate" {
		owner.started, owner.release = make(chan struct{}), make(chan struct{})
		gateReturned, done := make(chan struct{}), make(chan error, 1)
		go func() {
			_, err := managed.SubmitPromptAndEnqueue(ctx, prompt, delivery, "autoAcceptEdits", nil, 5, 5000, func() { notified = true }, func(enqueue func()) error { enqueue(); close(gateReturned); return nil })
			done <- err
		}()
		select {
		case <-gateReturned:
		case <-time.After(3 * time.Second):
			t.Fatal("enqueue gate blocked on host")
		}
		select {
		case <-owner.started:
		case <-time.After(3 * time.Second):
			t.Fatal("host call did not start")
		}
		close(owner.release)
		select {
		case err := <-done:
			if err != nil {
				t.Fatal(err)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("submission did not finish")
		}
		return
	}
	if scenario != "delivered" && scenario != "preexisting dirty" && scenario != "stale epoch" && scenario != "missing fence" {
		attemptCtx, cancel := context.WithCancel(ctx)
		defer cancel()
		if scenario == "gate denied" {
			_, err = managed.SubmitPromptAndEnqueue(ctx, prompt, delivery, "autoAcceptEdits", nil, 5, 5000, notify, func(func()) error { return errors.New("enqueue stopped") })
		} else {
			_, err = managed.SubmitPromptAndNotify(attemptCtx, prompt, delivery, "autoAcceptEdits", 5, 5000, func() { notify(); cancel() })
		}
		if err == nil || !notified || len(owner.actions) != 0 {
			t.Fatalf("cancelled attempt: notified=%v calls=%v err=%v", notified, owner.actions, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if err != nil || intent == nil || intent.State != "attempting" || intent.Phase != "prepared" || intent.Receipt != nil {
			t.Fatalf("lost prepared intent: %+v %v", intent, err)
		}
		restoredColumns, err := querySessionColumns(ctx, conn, cols.ID)
		if err != nil || len(restoredColumns) != 1 {
			t.Fatalf("reload columns: %v", err)
		}
		restored, err := ProjectSession(restoredColumns[0])
		if err != nil {
			t.Fatal(err)
		}
		encoded, _ := json.Marshal(restored)
		var skeleton map[string]json.RawMessage
		_ = json.Unmarshal(encoded, &skeleton)
		replacementLive := NewLiveSessions(db)
		if err = replacementLive.Put(skeleton); err != nil {
			t.Fatal(err)
		}
		if _, _, err = replacementLive.BeginSessionUpdate(ctx, cols.ID); err != nil {
			t.Fatal(err)
		}
		replacementManager := NewStableRuntimeManager(replacementLive, nil)
		replacement := &ManagedStableAttachment{manager: replacementManager, taskID: cols.ID, attachment: &StableAttachment{live: replacementLive, row: row}, owner: owner}
		replacementManager.attachments[cols.ID] = replacement
		if _, err = replacement.SubmitSavedPrompt(ctx, delivery); err == nil || len(owner.actions) != 0 {
			t.Fatal("unconfirmed prepared prompt was resent")
		}
		if scenario == "stop" || scenario == "gate denied" {
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_prepared_stop BEFORE UPDATE ON go_stable_submission_intents WHEN NEW.phase='cancelled' BEGIN SELECT RAISE(ABORT,'stop failure'); END`); err != nil {
				t.Fatal(err)
			}
			_, err = replacement.Stop(ctx, "", "", 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil })
			if err == nil {
				t.Fatal("expected intent cancellation failure")
			}
			visible, getErr := replacementLive.Get(cols.ID)
			intent, loadErr := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
			if getErr != nil || loadErr != nil || intent == nil || intent.Phase != "prepared" || !strings.Contains(string(visible["turns"]), `"status":"running"`) {
				t.Fatalf("failed stop did not roll back: intent=%+v err=%v load=%v", intent, getErr, loadErr)
			}
			if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_prepared_stop`); err != nil {
				t.Fatal(err)
			}
			_, err = replacement.Stop(ctx, "", "", 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil })
			if err != nil {
				t.Fatal(err)
			}
			intent, err = LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
			if err != nil || intent == nil || intent.Phase != "cancelled" || stableIntentAmbiguous(*intent) {
				t.Fatalf("prepared stop: %+v %v", intent, err)
			}
			if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("cancelled prompt republished") }); err == nil || len(owner.actions) != 0 {
				t.Fatal("cancelled prompt dispatched")
			}
			return
		}
		if scenario == "mode changed" {
			snapshot, oldColumns, err := replacementLive.BeginSessionUpdate(ctx, cols.ID)
			if err != nil {
				t.Fatal(err)
			}
			changed := cloneSession(snapshot)
			changed["runtime_mode"] = json.RawMessage(`"ask"`)
			newColumns, err := TaskMetadataColumns(oldColumns, changed)
			if err != nil {
				t.Fatal(err)
			}
			if err = replacementLive.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: changed, Columns: newColumns}}); err != nil {
				t.Fatal(err)
			}
			if got, err := LoadActiveDaemonRoute(ctx, conn, cols.ID); err != nil || got != "" {
				t.Fatalf("ordinary edit was recertified: %q %v", got, err)
			}
			if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("mode-changed prompt republished") }); err == nil || len(owner.actions) != 0 {
				t.Fatal("mode-changed prompt dispatched")
			}
			return
		}
		if scenario == "uncertain" {
			owner.fail = true
		}
		republished := false
		receipt, err := replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(saved SubmittedPrompt) {
			if scenario == "stop during notification" {
				if err := replacementLive.RecordUserStop(ctx, cols.ID, 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil }); err != nil {
					t.Fatal(err)
				}
			}
			if saved.Message != prompt.Message || saved.MessageID != prompt.MessageID || saved.TurnID != prompt.TurnID {
				t.Fatalf("wrong recovered event: %+v", saved)
			}
			republished = true
		})
		if !republished {
			t.Fatal("prepared prompt not republished")
		}
		intent, loadErr := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if scenario == "stop during notification" {
			if err == nil || loadErr != nil || intent == nil || intent.Phase != "cancelled" || len(owner.actions) != 0 {
				t.Fatalf("concurrent stop dispatched: intent=%+v calls=%v err=%v load=%v", intent, owner.actions, err, loadErr)
			}
			return
		}
		if loadErr != nil || intent == nil || intent.Phase != "attempting" {
			t.Fatalf("attempt was not fenced: %+v %v", intent, loadErr)
		}
		if scenario == "uncertain" {
			if err == nil || len(owner.actions) != 1 || !stableIntentAmbiguous(*intent) {
				t.Fatalf("uncertain resume: actions=%v err=%v", owner.actions, err)
			}
			return
		}
		if err != nil || len(owner.actions) != 2 || string(receipt.Disposition) != `{"state":"providerAccepted"}` {
			t.Fatalf("prepared resume: actions=%v err=%v", owner.actions, err)
		}
		if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("delivered prompt republished") }); err == nil {
			t.Fatal("delivered prompt resumed twice")
		}
		return
	}
	receipt, err := managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify)
	if err != nil || !notified || string(receipt.Disposition) != `{"state":"providerAccepted"}` || len(owner.actions) != 2 || owner.actions[0] != "permitDispatch" || owner.actions[1] != "submit" {
		t.Fatalf("submission: actions=%v notified=%v err=%v", owner.actions, notified, err)
	}
	notified = false
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 2 {
		t.Fatal("duplicate prompt emitted again")
	}
}

func TestPromptConfigurationRequiresExactCurrentOptions(t *testing.T) {
	snapshot := map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"ask"`), "model": json.RawMessage(`"chosen"`), "service_tier": json.RawMessage(`""`)}
	for _, tc := range []struct {
		name, raw string
		ok        bool
	}{
		{"same", `{"provider":"codex","options":{"mode":"ask","model":"chosen","serviceTier":""}}`, true},
		{"different provider", `{"provider":"devin","options":{"mode":"ask","model":"chosen","serviceTier":""}}`, false},
		{"different mode", `{"provider":"codex","options":{"mode":"fullAccess","model":"chosen","serviceTier":""}}`, false},
		{"empty differs from null", `{"provider":"codex","options":{"mode":"ask","model":"chosen"}}`, false},
		{"duplicate field", `{"provider":"codex","provider":"devin","options":{"mode":"ask"}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			err := matchStablePromptConfiguration(snapshot, json.RawMessage(tc.raw), false)
			if (err == nil) != tc.ok {
				t.Fatalf("match=%v err=%v", tc.ok, err)
			}
		})
	}
}
