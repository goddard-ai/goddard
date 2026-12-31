package providerbridge

import (
	"bufio"
	"bytes"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

func TestCopilotPermissionScope(t *testing.T) {
	for _, mode := range []string{"ask", "auto", "fullAccess", "autoAcceptEdits"} {
		for _, managed := range []any{false, true, "invalid", nil} {
			var child, out bytes.Buffer
			c := streamSession{session: "session", prompt: "active", out: json.NewEncoder(&out), pending: map[string]control{}, cop: &copilotSession{in: &child, mode: mode, calls: map[int]string{}}}
			if err := c.copilotRequest("permission", nil, object{"requestId": "req", "permissionRequest": object{"kind": "shell", "command": "goddard-agent read task", "managedApprovalRequired": managed}}); err != nil {
				t.Fatal(err)
			}
			automatic := (mode == "fullAccess" || mode == "autoAcceptEdits") && managed == false
			if automatic {
				raw, err := providers.ReadCopilotFrame(bufio.NewReader(&child))
				if err != nil || !bytes.Contains(raw, []byte("approve-once")) || out.Len() != 0 {
					t.Fatal("missing one-shot approval")
				}
			} else if child.Len() != 0 || out.Len() == 0 || (managed != false && bytes.Contains(out.Bytes(), []byte(`"kind":"execute"`))) {
				t.Fatalf("unexpected permission routing for %s %v", mode, managed)
			}
		}
	}
}

func TestCopilotDelayedErrorCannotSettleNextTurn(t *testing.T) {
	var out bytes.Buffer
	c := streamSession{prompt: "second", out: json.NewEncoder(&out), cop: &copilotSession{sendID: 2, calls: map[int]string{1: "session.send", 2: "session.send"}}}
	if err := c.copilotResponse(object{"id": float64(1), "error": object{"message": "stale"}}); err != nil || out.Len() != 0 || c.prompt != "second" {
		t.Fatal("stale response settled next turn")
	}
}

func TestCopilotSwitchRequiresConfirmation(t *testing.T) {
	for _, result := range []object{
		{"modelId": "new", "deferred": true},
		{"modelId": "new", "confirmation": object{}},
		{"modelId": "new", "status": "confirmation_required"},
		{"modelId": "new", "modelState": object{"contextTier": "default"}},
		{"modelId": "other"},
		{},
	} {
		var child, out bytes.Buffer
		c := streamSession{model: "old", session: "session", out: json.NewEncoder(&out), cop: &copilotSession{in: &child, calls: map[int]string{}}}
		if err := c.copilotSwitch("switch", "new", "high", "long_context"); err != nil {
			t.Fatal(err)
		}
		if err := c.copilotResponse(object{"id": 1.5, "result": object{"modelId": "new"}}); err != nil || out.Len() != 0 {
			t.Fatal("accepted incorrect response ID")
		}
		if err := c.copilotResponse(object{"id": float64(1), "result": result}); err == nil || out.Len() != 0 || c.model != "old" {
			t.Fatalf("accepted unconfirmed switch: %v", result)
		}
	}
}
