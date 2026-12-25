package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type steerResumeOwner struct {
	stopFixture
	resumes int
}

func (o *steerResumeOwner) ResumeAgentQueueAfterUserSteer() error {
	o.resumes++
	return nil
}

func TestUnsupportedSteerRetainsSubmissionAndReportsRejection(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	const runtime = "00000000-0000-4000-8000-000000000050"
	const id = "00000000-0000-4000-8000-000000000051"
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, Now: func() uint64 { return 99 }, NewID: func() (string, error) { return id, nil }}
	owner := &steerResumeOwner{stopFixture: stopFixture{task: fixtureID}}
	if err := b.Bind(fixtureID, runtime, owner); err != nil {
		t.Fatal(err)
	}
	call := func(command string) error {
		t.Helper()
		out, err := b.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: json.RawMessage(command)}, "")
		if err == nil && string(out) != `{"status":"ok","payload":{"type":"ack"}}` {
			t.Fatalf("outcome %s", out)
		}
		return err
	}
	expect := func(kind string) transport.HubMessage {
		t.Helper()
		select {
		case msg := <-sub.Messages:
			if msg.Type != kind {
				t.Fatalf("message %+v, want %s", msg, kind)
			}
			return msg
		default:
			t.Fatalf("missing %s", kind)
			return transport.HubMessage{}
		}
	}
	if err := call(`{"type":"steer","prompt":"keep going"}`); err != nil {
		t.Fatal(err)
	}
	if owner.resumes != 1 {
		t.Fatal("validated user steer did not release the agent queue hold")
	}
	expect("taskStateChanged")
	event := expect("event")
	if event.Event.Kind != "steerRejected" {
		t.Fatalf("event %+v", event)
	}
	var payload map[string]any
	if err := json.Unmarshal(event.Event.Payload, &payload); err != nil || payload["submissionId"] != id || payload["message"] != "keep going" || payload["hidden"] != false || payload["reason"] != "the stable runtime adapter cannot steer an executing turn" {
		t.Fatalf("rejection %s %v", event.Event.Payload, err)
	}
	restarted, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(snapshot["queued_messages"]), id) || !strings.Contains(string(snapshot["queued_messages"]), "keep going") {
		t.Fatalf("missing persisted submission: %s", snapshot["queued_messages"])
	}
	// Reusing an identity with different content is rejected without events.
	if err := call(`{"type":"steer","prompt":"different","queuedMessage":{"id":"` + id + `","content":"different","created_at":99}}`); err == nil {
		t.Fatal("accepted conflicting steer identity")
	}
	if owner.resumes != 1 {
		t.Fatal("invalid steer released the agent queue hold")
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("failed steer emitted %+v", msg)
	default:
	}
	// Hidden context injections never create a user queue entry.
	if err := call(`{"type":"steer","prompt":"context","hidden":true}`); err != nil {
		t.Fatal(err)
	}
	event = expect("event")
	if json.Unmarshal(event.Event.Payload, &payload) != nil || payload["submissionId"] != nil || payload["hidden"] != true {
		t.Fatalf("hidden rejection %s", event.Event.Payload)
	}
	if err := call(`{"type":"steer","prompt":"context","hidden":true,"queuedMessage":{"id":"invalid"}}`); err == nil {
		t.Fatal("accepted malformed hidden queued message")
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("unexpected event %+v", msg)
	default:
	}
	// A submission already recorded in a turn is settled without another rejection.
	if err := call(`{"type":"steer","prompt":"visible prompt","queuedMessage":{"id":"00000000-0000-4000-8000-000000000012","content":"visible prompt","created_at":5}}`); err != nil {
		t.Fatal(err)
	}
	expect("taskStateChanged")
	select {
	case msg := <-sub.Messages:
		t.Fatalf("settled steer emitted %+v", msg)
	default:
	}
	// Failed persistence must not claim a rejected delivery or publish a change.
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_steer_write BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = call(`{"type":"steer","prompt":"write failure","queuedMessage":{"id":"00000000-0000-4000-8000-000000000052","content":"write failure","created_at":99}}`); err == nil {
		t.Fatal("steer succeeded despite failed persistence")
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("failed persistence emitted %+v", msg)
	default:
	}
	_, err = b.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: "00000000-0000-4000-8000-000000000053", Command: json.RawMessage(`{"type":"steer","prompt":"stale"}`)}, "")
	if err == nil {
		t.Fatal("stale runtime accepted")
	}
}

func TestUnsupportedSteerRejectsArchivedTask(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	if _, err := db.ExecContext(ctx, `UPDATE sessions SET archived_at=20 WHERE id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	const runtime = "00000000-0000-4000-8000-000000000050"
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, NewID: func() (string, error) { return "00000000-0000-4000-8000-000000000051", nil }}
	if err = b.Bind(fixtureID, runtime, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	_, err = b.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: json.RawMessage(`{"type":"steer","prompt":"archived"}`)}, "")
	if err == nil || !strings.Contains(err.Error(), "archived") {
		t.Fatalf("archived steer: %v", err)
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("archived steer emitted %+v", msg)
	default:
	}
}

func TestUnsupportedSteerRejectsTaskChangedDuringPreparation(t *testing.T) {
	for _, change := range []string{"boss", "archive"} {
		t.Run(change, func(t *testing.T) {
			ctx := context.Background()
			db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
			defer db.Close()
			live, err := storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			const runtime = "00000000-0000-4000-8000-000000000050"
			const id = "00000000-0000-4000-8000-000000000051"
			b := &StableRuntimeBackend{Hub: hub, Sessions: live, NewID: func() (string, error) {
				snapshot, columns, err := live.BeginSessionUpdate(ctx, fixtureID)
				if err != nil {
					return "", err
				}
				candidate := make(map[string]json.RawMessage, len(snapshot))
				for key, value := range snapshot {
					candidate[key] = append(json.RawMessage(nil), value...)
				}
				if change == "boss" {
					candidate["boss_managed"] = json.RawMessage("true")
					columns.BossManaged = true
				} else {
					candidate["archived_at"] = json.RawMessage("20")
					archived := uint64(20)
					columns.ArchivedAt = &archived
				}
				if err := live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}); err != nil {
					return "", err
				}
				return id, nil
			}}
			if err := b.Bind(fixtureID, runtime, &stopFixture{task: fixtureID}); err != nil {
				t.Fatal(err)
			}
			_, err = b.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: json.RawMessage(`{"type":"steer","prompt":"keep going"}`)}, "")
			want := "Boss-managed"
			if change == "archive" {
				want = "archived"
			}
			if err == nil || !strings.Contains(err.Error(), want) {
				t.Fatalf("steer accepted after %s: %v", change, err)
			}
			restarted, err := storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
			if err != nil {
				t.Fatal(err)
			}
			if strings.Contains(string(snapshot["queued_messages"]), id) {
				t.Fatalf("steer was queued after %s: %s", change, snapshot["queued_messages"])
			}
			select {
			case msg := <-sub.Messages:
				t.Fatalf("rejected steer emitted %+v", msg)
			default:
			}
		})
	}
}

func TestUnsupportedSteerFencesRuntimeReplacement(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const oldRuntime = "00000000-0000-4000-8000-000000000050"
	const newRuntime = "00000000-0000-4000-8000-000000000052"
	const id = "00000000-0000-4000-8000-000000000051"
	entered, release := make(chan struct{}), make(chan struct{})
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, NewID: func() (string, error) {
		close(entered)
		select {
		case <-release:
			return id, nil
		case <-ctx.Done():
			return "", ctx.Err()
		}
	}}
	if err := b.Bind(fixtureID, oldRuntime, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	steerDone := make(chan error, 1)
	request := transport.Request{SessionID: fixtureID, RuntimeID: oldRuntime, Command: json.RawMessage(`{"type":"steer","prompt":"keep going"}`)}
	go func() { _, err := b.Handle(ctx, request, ""); steerDone <- err }()
	select {
	case <-entered:
	case <-time.After(3 * time.Second):
		t.Fatal("steer did not enter route")
	}
	bindStarted, bindDone := make(chan struct{}), make(chan error, 1)
	go func() { close(bindStarted); bindDone <- b.Bind(fixtureID, newRuntime, &stopFixture{task: fixtureID}) }()
	<-bindStarted
	select {
	case err := <-bindDone:
		close(release)
		t.Fatalf("replacement passed active steer: %v", err)
	case <-time.After(50 * time.Millisecond):
	}
	close(release)
	select {
	case err := <-steerDone:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("steer did not finish")
	}
	select {
	case err := <-bindDone:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("replacement did not finish")
	}
	if _, err := b.Handle(ctx, request, ""); err == nil {
		t.Fatal("retired runtime accepted a steer")
	}
	restarted, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Count(string(snapshot["queued_messages"]), id) != 1 {
		t.Fatalf("unexpected retained submissions: %s", snapshot["queued_messages"])
	}
}
