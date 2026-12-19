package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCancelQueuedPromptPreservesUserQueueAndPublishes(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	userID := "00000000-0000-4000-8000-000000000022"
	agentID := "00000000-0000-4000-8000-000000000010"
	if err = live.SetDesktopQueuedPrompt(ctx, fixtureID, userID, json.RawMessage(`{"id":"`+userID+`","content":"user follow-up","created_at":6}`)); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := "00000000-0000-4000-8000-000000000042"
	rt := &StableRuntimeBackend{Hub: hub}
	if err = rt.Bind(fixtureID, runtime, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	subscriber, err := hub.Subscribe(transport.Admission{}, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(subscriber)
	b := &FixtureMetadataBackend{Sessions: live, Hub: hub, SaveGate: rt.WithTaskStateSave, Now: func() uint64 { return 99 }}
	req := func(id string) transport.Request {
		return transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"cancelQueuedPrompt","queuedMessageId":"` + id + `"}`)}
	}
	if _, err = b.Handle(ctx, req(agentID), fixtureID); err == nil {
		t.Fatal("agent credential accepted")
	}
	if _, err = b.Handle(ctx, req(userID), ""); err == nil {
		t.Fatal("user-owned follow-up was removed")
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_agent_cancel BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = b.Handle(ctx, req(agentID), ""); err == nil {
		t.Fatal("failed cancellation succeeded")
	}
	select {
	case event := <-subscriber.Messages:
		t.Fatalf("failed cancellation published: %+v", event)
	default:
	}
	failed, _, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil || !strings.Contains(string(failed["queued_messages"]), agentID) {
		t.Fatalf("failed cancellation lost agent prompt: %s %v", failed["queued_messages"], err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER reject_agent_cancel`); err != nil {
		t.Fatal(err)
	}
	result, err := b.Handle(ctx, req(agentID), "")
	if err != nil || string(result) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("cancel %s: %v", result, err)
	}
	select {
	case got := <-subscriber.Messages:
		if got.Event.Kind != "queuedMessagesChanged" || string(got.Event.Payload) != `{"messages":[]}` {
			t.Fatalf("queue event %+v", got)
		}
	default:
		t.Fatal("queue event missing")
	}
	restarted, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(snapshot["queued_messages"]), agentID) || !strings.Contains(string(snapshot["queued_messages"]), userID) || string(snapshot["updated_at"]) != "99" {
		t.Fatalf("reloaded queue %s updated %s", snapshot["queued_messages"], snapshot["updated_at"])
	}
	if _, err = b.Handle(ctx, req(agentID), ""); err != nil {
		t.Fatalf("repeat cancellation: %v", err)
	}
}
