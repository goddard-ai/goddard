package backend

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestRustClientWireFixtures(t *testing.T) {
	binary := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_DRIVER_WIRE_ORACLE to the Rust driver wire oracle")
	}
	out, err := exec.CommandContext(t.Context(), binary, "client").CombinedOutput()
	if err != nil {
		t.Fatalf("Rust fixtures: %v: %s", err, out)
	}
	var fixtures struct {
		Hello, Save, Draft json.RawMessage
		Cards              []struct {
			Event  transport.DriverEvent
			Detail bool
		}
	}
	if err := json.Unmarshal(out, &fixtures); err != nil {
		t.Fatal(err)
	}

	t.Run("hello", func(t *testing.T) {
		first, err := transport.DecodeFirstMessage(fixtures.Hello)
		if err != nil {
			t.Fatal(err)
		}
		want := transport.Hello{
			ProtocolVersion: 21, Token: "fixture-token", ClientID: "00000000-0000-0000-0000-000000000002",
			ResumeFrom: []transport.ReplayCursor{{
				SessionID: "00000000-0000-0000-0000-000000000000",
				RuntimeID: "00000000-0000-0000-0000-000000000001",
				Epoch:     "00000000-0000-0000-0000-000000000003", Sequence: 9,
			}},
		}
		if !reflect.DeepEqual(first.Hello, &want) {
			t.Fatalf("unexpected hello: %+v", first.Hello)
		}
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(fixtures.Hello, &fields); err != nil {
			t.Fatal(err)
		}
		if _, ok := fields["protocol_version"]; ok {
			t.Fatal("unexpected snake_case protocol version")
		}
	})

	t.Run("activity filtering", func(t *testing.T) {
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		const session = "00000000-0000-0000-0000-000000000008"
		const runtime = "00000000-0000-0000-0000-000000000009"
		hub.BeginRuntime(session, runtime)
		subscribe := func(detail bool) *transport.Subscription {
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { hub.Unsubscribe(sub) })
			if !hub.SetTaskView(sub, session, transport.TaskViewInterest{Generation: 1, Detail: detail}) {
				t.Fatal("failed to set view")
			}
			return sub
		}
		hidden, open := subscribe(false), subscribe(true)
		tools := []string{"boss_summon", "memory_record", "read_file"}
		if len(fixtures.Cards) != len(tools) {
			t.Fatalf("got %d cards", len(fixtures.Cards))
		}
		for i, card := range fixtures.Cards {
			var payload struct {
				Tool string `json:"tool_name"`
			}
			if err := json.Unmarshal(card.Event.Payload, &payload); err != nil {
				t.Fatal(err)
			}
			if payload.Tool != tools[i] || card.Event.Kind != "richActivity" || card.Detail != (payload.Tool == "read_file") {
				t.Fatalf("unexpected Rust classification for %s", tools[i])
			}
			hub.Emit(session, runtime, card.Event, true)
			for _, sub := range []*transport.Subscription{hidden, open} {
				want := sub == open || !card.Detail
				select {
				case msg := <-sub.Messages:
					if !want || !reflect.DeepEqual(msg.Event, card.Event) {
						t.Fatalf("unexpected delivery for %s (open=%v)", payload.Tool, sub == open)
					}
				default:
					if want {
						t.Fatalf("missing %s (open=%v)", payload.Tool, sub == open)
					}
				}
			}
		}
	})

	t.Run("save tails", func(t *testing.T) {
		save, err := storage.DecodeSessionSaveInput(fixtures.Save)
		if err != nil {
			t.Fatal(err)
		}
		want := storage.SessionSaveTail{SessionID: "00000000-0000-0000-0000-000000000007", MessagesFrom: 3, TranscriptBlocksFrom: 2, PrefixSignature: 42}
		if len(save.Tails) != 1 || save.Tails[0] != want {
			t.Fatalf("unexpected tails: %+v", save.Tails)
		}
		var legacy map[string]json.RawMessage
		if err := json.Unmarshal(fixtures.Save, &legacy); err != nil {
			t.Fatal(err)
		}
		delete(legacy, "sessionTails")
		raw, err := json.Marshal(legacy)
		if err != nil {
			t.Fatal(err)
		}
		full, err := storage.DecodeSessionSaveInput(raw)
		if err != nil {
			t.Fatal(err)
		}
		if len(full.Tails) != 0 {
			t.Fatal("legacy save must be a full save")
		}
	})

	t.Run("new session draft", func(t *testing.T) {
		const project = "00000000-0000-0000-0000-000000000007"
		root := t.TempDir()
		b := ComposerDraftBackend{Store: storage.NewComposerDraftStore(root), Enabled: func(context.Context) bool { return true }}
		if _, err := b.Handle(t.Context(), transport.Request{Command: fixtures.Draft}, ""); err != nil {
			t.Fatal(err)
		}
		raw, err := storage.NewComposerDraftStore(root).Load()
		if err != nil {
			t.Fatal(err)
		}
		var stored struct {
			NewSessions map[string]struct{ Text string } `json:"new_sessions"`
		}
		if err := json.Unmarshal(raw, &stored); err != nil {
			t.Fatal(err)
		}
		if len(stored.NewSessions) != 1 || stored.NewSessions[project].Text != "unfinished" {
			t.Fatalf("unexpected draft: %s", raw)
		}
	})
}
