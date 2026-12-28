package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAgentArchiveRequiresLiveApproval(t *testing.T) {
	for _, choice := range []string{"archive", "deny", "cancel", "revoke", "retire"} {
		t.Run(choice, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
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
			var enabled atomic.Bool
			metadata := &FixtureMetadataBackend{Sessions: live, Hub: hub, ArchiveAuthority: ArchiveAuthority(db, enabled.Load)}
			b := &StableRuntimeBackend{Sessions: live, Hub: hub, Fallback: metadata}
			metadata.BindRuntime(b)
			if err := b.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			req := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(fmt.Sprintf(`{"type":"agentProposeArchive","taskIds":[%q,%q],"reason":"  done  "}`, fixtureID, fixtureID))}
			if _, err := b.Handle(ctx, req, fixtureID); err == nil {
				t.Fatal("tools disabled")
			}
			enabled.Store(true)
			if _, err := b.Handle(ctx, req, ""); err == nil {
				t.Fatal("unscoped proposal")
			}
			result := make(chan error, 1)
			go func() { _, err := b.Handle(ctx, req, fixtureID); result <- err }()
			var card struct{ RequestID, Title, Detail string }
			select {
			case msg := <-sub.Messages:
				if msg.Event.Kind != "permission" || json.Unmarshal(msg.Event.Payload, &card) != nil || card.Title != "Archive Task?" || !strings.HasPrefix(card.RequestID, "agent-archive-") || card.Detail != "The agent wants to archive “Task”.\nReason: done" {
					t.Fatalf("unexpected card %+v", card)
				}
			case err := <-result:
				t.Fatalf("premature result %v", err)
			case <-ctx.Done():
				t.Fatal(ctx.Err())
			}
			if _, err := b.Handle(ctx, req, fixtureID); err == nil {
				t.Fatal("duplicate proposal")
			}
			answer := req
			option := choice
			if choice == "revoke" {
				enabled.Store(false)
				option = "archive"
			}
			answer.Command = json.RawMessage(fmt.Sprintf(`{"type":"respond","requestId":%q,"optionId":%q}`, card.RequestID, option))
			if _, err := b.Handle(ctx, answer, fixtureID); err == nil {
				t.Fatal("self approved")
			}
			switch choice {
			case "cancel":
				cancel()
			case "retire":
				b.Unbind(fixtureID, fixtureProject)
			default:
				if _, err := b.Handle(ctx, answer, ""); err != nil {
					t.Fatal(err)
				}
				if _, err := b.Handle(ctx, answer, ""); err == nil {
					t.Fatal("replayed approval")
				}
			}
			select {
			case err := <-result:
				if (err == nil) != (choice == "archive") {
					t.Fatalf("archive result: %v", err)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("proposal still parked")
			}
			persisted, err := storage.LoadLiveSessions(t.Context(), db)
			if err != nil {
				t.Fatal(err)
			}
			row, err := persisted.Get(fixtureID)
			if err != nil {
				t.Fatal(err)
			}
			if archived := len(row["archived_at"]) != 0 && string(row["archived_at"]) != "null"; archived != (choice == "archive") {
				t.Fatalf("archive persisted: %v", archived)
			}
		})
	}
}
