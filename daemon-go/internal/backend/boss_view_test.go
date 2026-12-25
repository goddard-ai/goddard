package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestBossViewActivatesBeforeReadingHumanState(t *testing.T) {
	ctx := context.Background()
	request := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"view"}}`)}
	active := false
	b := BossViewBackend{
		Enabled: func(context.Context) bool { return true },
		Activate: func(context.Context) error {
			active = true
			return nil
		},
		Snapshot: func(context.Context) (json.RawMessage, error) {
			if !active {
				t.Fatal("read before activation")
			}
			return json.RawMessage(`{"revision":4}`), nil
		},
	}
	if _, err := b.Handle(ctx, request, "employee"); err == nil || active {
		t.Fatal("agent received the human view or activated the service")
	}
	raw, err := b.Handle(ctx, request, "")
	if err != nil || string(raw) != `{"payload":{"result":{"type":"state","state":{"revision":4}},"type":"boss"},"status":"ok"}` {
		t.Fatalf("result=%s err=%v", raw, err)
	}
}

func TestBossViewScopesCoordinatorState(t *testing.T) {
	ctx := context.Background()
	request := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"view"}}`)}
	b := BossViewBackend{
		Enabled:     func(context.Context) bool { return true },
		Activate:    func(context.Context) error { return nil },
		FenceCaller: func(context.Context, string) error { return nil },
		Snapshot: func(context.Context) (json.RawMessage, error) {
			return json.RawMessage(`{
				"sessionId":"20000000-0000-4000-8000-000000000001",
				"counsel":{"reviewedActivity":"private-review"},
				"instructionPins":["private-obligation"],
				"employees":[
					{"sessionId":"20000000-0000-4000-8000-000000000002","bossAuthority":true},
					{"sessionId":"20000000-0000-4000-8000-000000000003","bossAuthority":true,"expired":true}
				]
			}`), nil
		},
	}
	for _, tt := range []struct {
		caller           string
		wantPins, denied bool
	}{
		{"20000000-0000-4000-8000-000000000001", true, false},
		{"20000000-0000-4000-8000-000000000002", false, false},
		{"20000000-0000-4000-8000-000000000004", false, true},
	} {
		raw, err := b.Handle(ctx, request, tt.caller)
		if tt.denied {
			if err == nil || raw != nil {
				t.Fatalf("unknown caller: result=%s err=%v", raw, err)
			}
			continue
		}
		if err != nil || strings.Contains(string(raw), "private-review") || strings.Contains(string(raw), "private-obligation") != tt.wantPins {
			t.Fatalf("caller=%s result=%s err=%v", tt.caller, raw, err)
		}
	}
}
