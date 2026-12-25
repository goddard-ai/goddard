package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
)

func TestUserStopFinalizesTurnAndIgnoresLateSettlement(t *testing.T) {
	const turn = "00000000-0000-4000-8000-000000000001"
	const notice = "00000000-0000-4000-8000-000000000002"
	for _, tc := range []struct{ name, started, assistant, want string }{
		{"before provider", `false`, ``, "not started"},
		{"provider started", `true`, ``, "stopped"},
		{"assistant replied", `true`, `,{"id":"00000000-0000-4000-8000-000000000003","turn_id":"` + turn + `","role":"assistant","content":"reply","created_at":1,"streaming":true}`, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			session := map[string]json.RawMessage{
				"turns":             json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","provider_turn_started":` + tc.started + `,"started_at":1}]`),
				"messages":          json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000004","turn_id":"` + turn + `","role":"user","content":"work","created_at":1,"streaming":false}` + tc.assistant + `]`),
				"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + turn + `","content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000005","kind":"reasoning","title":"Reasoning","detail":null,"failed":false,"complete":false,"reasoning":{"content":"thinking","started_at_ms":1000,"finished_at_ms":0}}]}}]`),
			}
			before := cloneSession(session)
			columns, candidate, err := projectUserStop(SessionColumns{Status: "working"}, session, 5, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return notice, nil })
			if err != nil {
				t.Fatal(err)
			}
			if columns.Status != "idle" || columns.LastReplyAt == nil || *columns.LastReplyAt != 5 || !strings.Contains(string(candidate["turns"]), `"interruption":"you"`) || !strings.Contains(string(candidate["turns"]), `"completed_at":5`) {
				t.Fatalf("stop state: %+v %s", columns, candidate["turns"])
			}
			if strings.Contains(string(candidate["messages"]), `"streaming":true`) || strings.Contains(string(candidate["messages"]), `"kind":"stopped"`) != (tc.want != "") || (tc.want != "" && !strings.Contains(string(candidate["messages"]), tc.want)) {
				t.Fatalf("stop messages: %s", candidate["messages"])
			}
			if !strings.Contains(string(candidate["transcript_blocks"]), `"finished_at_ms":5000`) || !strings.Contains(string(candidate["transcript_blocks"]), `"complete":true`) {
				t.Fatalf("unfinished activity: %s", candidate["transcript_blocks"])
			}
			if string(session["turns"]) != string(before["turns"]) || string(session["messages"]) != string(before["messages"]) {
				t.Fatal("projection mutated source")
			}
			after, late, err := ProjectStableTextPage(columns, candidate, []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCancelled","turnId":"` + turn + `"}}`)}, 6, 6000, func() (string, error) { t.Fatal("late cancellation created a message"); return "", nil })
			if err != nil || after.Status != "idle" || !strings.Contains(string(late["turns"]), `"interruption":"you"`) {
				t.Fatalf("late settlement changed stop: %+v %s %v", after, late["turns"], err)
			}
		})
	}
}

func TestManagedStopPersistsAfterUnknownCancelAndStillCancelsOnWriteFailure(t *testing.T) {
	for _, tc := range []struct {
		name                                string
		failHost, failWrite, failFence      bool
		receipt                             string
		routeEpoch                          uint64
		missingFence, wantError, wantActive bool
	}{
		{name: "accepted", receipt: `{"state":"providerAccepted"}`, routeEpoch: 7, wantActive: true},
		{name: "lost cancel response", failHost: true, routeEpoch: 7, wantError: true},
		{name: "uncertain receipt", receipt: `{"state":"uncertain","stage":"acceptanceUnknown","detail":"lost"}`, routeEpoch: 7},
		{name: "stale epoch", receipt: `{"state":"providerAccepted"}`, routeEpoch: 8},
		{name: "missing fence", receipt: `{"state":"providerAccepted"}`, routeEpoch: 7, missingFence: true},
		{name: "stop persistence fails", failWrite: true, routeEpoch: 7, wantError: true, wantActive: true},
		{name: "resource fence persistence fails", failWrite: true, failFence: true, routeEpoch: 7, wantError: true, wantActive: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "working", CreatedAt: 1, UpdatedAt: 1}
			value, err := ProjectSession(cols)
			if err != nil {
				t.Fatal(err)
			}
			delete(value, "detail_loaded")
			value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "work", "created_at": 1, "streaming": false}}
			value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "turn_count": 1, "status": "running", "started_at": 1}}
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
			if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: cols.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live"}
			if err = SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			const daemonRuntime = "00000000-0000-4000-8000-000000000010"
			if err = writeStableDaemonRoute(ctx, conn, row, daemonRuntime, tc.routeEpoch, false); err != nil {
				t.Fatal(err)
			}
			if err = writeStableDaemonRoute(ctx, conn, row, daemonRuntime, tc.routeEpoch, true); err != nil {
				t.Fatal(err)
			}
			if err = WatchStableResourceLifecycle(ctx, conn, row); err != nil {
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
			if _, _, err = live.BeginSessionUpdate(ctx, cols.ID); err != nil {
				t.Fatal(err)
			}
			attachment := &StableAttachment{live: live, row: row, gate: stableDispatchGate{active: "00000000-0000-4000-8000-000000000007"}}
			owner := &cancellationCommander{attachment: attachment, receipt: tc.receipt}
			if tc.failHost {
				owner.failure = errors.New("lost response")
			}
			manager := NewStableRuntimeManager(live, nil)
			managed := &ManagedStableAttachment{manager: manager, taskID: cols.ID, attachment: attachment, owner: owner}
			manager.attachments[cols.ID] = managed
			cleanups := 0
			if err = managed.EnableResourceLifecycle(ctx, func(task, turn string) error {
				if task != cols.ID || turn != "00000000-0000-4000-8000-000000000007" {
					t.Fatalf("wrong cleanup owner: %s %s", task, turn)
				}
				cleanups++
				return nil
			}); err != nil {
				t.Fatal(err)
			}
			if tc.missingFence {
				if _, err = conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_messages_insert`); err != nil {
					t.Fatal(err)
				}
			}
			if tc.failFence {
				if _, err = conn.ExecContext(ctx, stableResourceStopSchema); err != nil {
					t.Fatal(err)
				}
				if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_resource_stop BEFORE INSERT ON go_stable_resource_stops BEGIN SELECT RAISE(ABORT,'injected fence failure'); END`); err != nil {
					t.Fatal(err)
				}
			} else if tc.failWrite {
				if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_user_stop BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected stop failure'); END`); err != nil {
					t.Fatal(err)
				}
			}
			notified := false
			var notificationErr error
			_, err = managed.StopCurrentAndNotify(ctx, "00000000-0000-4000-8000-000000000008", 5, StopLabels{Stopped: "Stopped", BeforeStart: "Not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000009", nil }, func(err error) { notified = true; notificationErr = err })
			if !notified || (notificationErr != nil) != tc.failWrite {
				t.Fatalf("wrong notification: called=%v err=%v", notified, notificationErr)
			}
			if (err != nil) != tc.wantError || owner.calls != 1 {
				t.Fatalf("stop result: calls=%d err=%v", owner.calls, err)
			}
			route, routeErr := LoadActiveDaemonRoute(ctx, conn, cols.ID)
			if routeErr != nil || (route == daemonRuntime) != tc.wantActive {
				t.Fatalf("stop route: %q %v", route, routeErr)
			}
			got, err := live.Get(cols.ID)
			if err != nil {
				t.Fatal(err)
			}
			if strings.Contains(string(got["turns"]), `"interruption":"you"`) == tc.failWrite {
				t.Fatalf("wrong published stop: %s", got["turns"])
			}
			var stored string
			if err = conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, cols.ID).Scan(&stored); err != nil {
				t.Fatal(err)
			}
			if strings.Contains(stored, `"interruption":"you"`) == tc.failWrite {
				t.Fatalf("wrong durable stop: %s", stored)
			}
			stop, err := loadStableResourceStop(ctx, conn, row)
			if err != nil || (stop == nil) != tc.failWrite || (stop != nil && (stop.turn != "00000000-0000-4000-8000-000000000007" || !stop.cleaned)) || (cleanups == 0) != tc.failWrite {
				t.Fatalf("resource stop did not commit atomically: %+v %v", stop, err)
			}
		})
	}
}
