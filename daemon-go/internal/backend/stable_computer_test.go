package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestStableComputerUseAvailability(t *testing.T) {
	const enabled = `"computer_use_enabled":true,"computer_use_experiment_enabled":true`
	request := transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"agentComputerUseRun","request":{"url":"https://example.invalid","goal":"fixture","values":{"field":"value"},"maxActions":3,"verify":{"textContains":["done"]}}}`)}
	for _, tc := range []struct{ doc, reason string }{
		{`{"computer_use_enabled":true}`, "computer_use_disabled"},
		{`{` + enabled + `}`, "jev_not_configured"},
		{`{` + enabled + `,"eval":{"backend":"typeSafe"}}`, "computer_use_unavailable_for_task"},
	} {
		b := evaluationFixture(t, tc.doc)
		b.ComputerUsePrincipal = func(context.Context, string) (bool, error) { return false, nil }
		reply, err := b.Handle(t.Context(), request, fixtureID)
		if err != nil || !strings.Contains(string(reply), `"reason":"`+tc.reason+`"`) || !strings.Contains(string(reply), `"actions":[]`) {
			t.Fatalf("%s: %s %v", tc.reason, reply, err)
		}
		if _, err := b.Handle(t.Context(), request, "another"); err == nil || !strings.Contains(err.Error(), "another task") {
			t.Fatal("cross-task request admitted")
		}
		for _, raw := range []string{`{"type":"agentComputerUse","code":"fixture"}`, `{"type":"agentComputerUseReset"}`} {
			cmd := transport.Request{Command: json.RawMessage(raw), SessionID: fixtureID}
			if _, err := b.Handle(t.Context(), cmd, fixtureID); err == nil || !strings.Contains(err.Error(), "computer use is") {
				t.Fatalf("unsupported runtime: %v", err)
			}
		}
		b.ComputerUsePrincipal = func(context.Context, string) (bool, error) { return true, nil }
		if _, err := b.Handle(t.Context(), request, fixtureID); err == nil || !strings.Contains(err.Error(), "delegates") {
			t.Fatal("Boss principal was allowed")
		}
	}
	for _, suffix := range []string{`"maxActions":256`, `"verify":{"unknown":1}`, `"values":null`, `"timeoutMs":-1`, `"verify":{"textContains":[null]}`, `"goal":"again"`} {
		if validComputerRun(json.RawMessage(`{"url":"https://example.invalid","goal":"test",` + suffix + `}`)) {
			t.Errorf("accepted %s", suffix)
		}
	}
}
