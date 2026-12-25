package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type recoveredRenameTestOwner struct {
	*stopFixture
	card    string
	payload json.RawMessage
}

func (*recoveredRenameTestOwner) LockAgentAskPublication(context.Context) (func(), error) {
	return func() {}, nil
}
func (*recoveredRenameTestOwner) PrepareAgentRenameCard(context.Context, string, string, json.RawMessage) error {
	return errors.New("unexpected new card")
}
func (o *recoveredRenameTestOwner) ClaimPreparedAgentRename(context.Context, string, *runtimeipc.InspectedIngress) (string, json.RawMessage, string, bool, error) {
	return o.card, o.payload, "once", true, nil
}

func TestRecoveredAgentRenameSettlesOnlyAfterDurableReceipt(t *testing.T) {
	const runtime = "00000000-0000-4000-8000-000000000002"
	const requestID = "00000000-0000-4000-8000-000000000003"
	const card = "agent-rename-00000000-0000-4000-8000-000000000004"
	for _, durable := range []bool{true, false} {
		t.Run(map[bool]string{true: "committed", false: "failed"}[durable], func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			payload, err := renamecard.Encode(card, "new", "old")
			if err != nil {
				t.Fatal(err)
			}
			owner := &recoveredRenameTestOwner{stopFixture: &stopFixture{task: fixtureID}, card: card, payload: payload}
			backend := &StableRuntimeBackend{Hub: hub}
			if err = backend.Bind(fixtureID, runtime, owner); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			completion := runtimeipc.NewIngressCompletion()
			observed := &runtimeipc.InspectedIngress{Request: runtimeipc.ForwardedRequest{RequestID: requestID}}
			ctx := runtimeipc.WithIngressRecovery(runtimeipc.WithIngressCompletion(context.Background(), completion), observed)
			request := transport.Request{SessionID: fixtureID, RuntimeID: runtime, RequestID: requestID, StableIngress: true, DeferredIngress: true}
			applied, err := backend.RequestAgentRenameApproval(ctx, request, fixtureID, "new", "old")
			if err != nil || !applied {
				t.Fatalf("recovered approval: %v, %v", applied, err)
			}
			select {
			case event := <-sub.Messages:
				t.Fatalf("premature settlement: %+v", event)
			default:
			}
			if durable {
				completion.Finish(nil)
			} else {
				completion.Finish(errors.New("receipt failed"))
			}
			select {
			case event := <-sub.Messages:
				if !durable || event.Event.Kind != "requestSettled" || !strings.Contains(string(event.Event.Payload), card) {
					t.Fatalf("settlement: %+v", event)
				}
			case <-time.After(100 * time.Millisecond):
				if durable {
					t.Fatal("committed receipt did not settle the card")
				}
			}
		})
	}
}

func TestAgentRenameInteractiveApproval(t *testing.T) {
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	for _, choice := range []string{"once", "always", "deny", "retire", "exit", "cancel"} {
		t.Run(choice, func(t *testing.T) {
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
			metadata := &FixtureMetadataBackend{Sessions: live, Hub: hub}
			backend := &StableRuntimeBackend{Hub: hub, Sessions: live, Fallback: metadata, NewID: func() (string, error) { return id, nil }}
			metadata.RenameApproval = backend.RequestAgentRenameApproval
			if err := backend.Bind(fixtureID, runtime, &stopFixture{task: fixtureID}); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			request := transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: json.RawMessage(`{"type":"agentRenameSelf","title":"  New name  "}`)}
			result := make(chan error, 1)
			go func() { _, err := backend.Handle(ctx, request, fixtureID); result <- err }()
			var card transport.HubMessage
			select {
			case card = <-sub.Messages:
			case <-ctx.Done():
				t.Fatal("permission not published")
			}
			if card.Event.Kind != "permission" || !strings.Contains(string(card.Event.Payload), `"requestId":"agent-rename-`+id+`"`) || !strings.Contains(string(card.Event.Payload), `"title":"Rename this task to “  New name  ”?"`) || !strings.Contains(string(card.Event.Payload), `"detail":"The agent wants to rename this task from “Task”."`) {
				t.Fatalf("permission: %+v", card)
			}
			if _, err := backend.Handle(ctx, request, fixtureID); err == nil {
				t.Fatal("second pending rename was accepted")
			}
			// A completed turn must not dismiss the daemon-owned card.
			hub.Emit(fixtureID, runtime, transport.DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
			<-sub.Messages
			select {
			case err := <-result:
				t.Fatalf("turn finished request: %v", err)
			default:
			}
			response := transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: json.RawMessage(`{"type":"respond","requestId":"agent-rename-` + id + `","optionId":"` + choice + `"}`)}
			switch choice {
			case "retire":
				backend.Unbind(fixtureID, runtime)
			case "exit":
				hub.Emit(fixtureID, runtime, transport.DriverEvent{Kind: "processExited", Payload: json.RawMessage(`null`)}, true)
			case "cancel":
				cancel()
			default:
				if _, err := backend.Handle(ctx, response, fixtureID); err == nil {
					t.Fatal("agent answered its own permission")
				}
				if _, err := backend.Handle(ctx, response, ""); err != nil {
					t.Fatal(err)
				}
				if _, err := backend.Handle(ctx, response, ""); err == nil {
					t.Fatal("permission answered twice")
				}
			}
			var renameErr error
			select {
			case renameErr = <-result:
			case <-time.After(5 * time.Second):
				t.Fatal("rename did not finish")
			}
			approved := choice == "once" || choice == "always"
			if (renameErr == nil) != approved {
				t.Fatalf("rename result: %v", renameErr)
			}
			var title string
			var allowed int
			if err := db.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureID).Scan(&title, &allowed); err != nil {
				t.Fatal(err)
			}
			if approved && (title != "New name" || allowed != 0) || !approved && (title != "Task" || allowed != 0) {
				t.Fatalf("title %q grant %d", title, allowed)
			}
		})
	}
}
