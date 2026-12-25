package backend

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestBossPromptRequiresProviderAcceptance(t *testing.T) {
	for _, tc := range []struct {
		state string
		want  bool
	}{
		{`{"state":"providerAccepted"}`, true},
		{`{"state":"terminal","outcome":{"kind":"completed"}}`, true},
		{`{"state":"locallyHeld"}`, false},
		{`{"state":"uncertain"}`, false},
		{`{"state":"terminal","outcome":{"kind":"failed"}}`, false},
	} {
		receipt := runtimeipc.CommandReceipt{CommandID: "command", Disposition: json.RawMessage(tc.state)}
		if got := acceptedBossReceipt(receipt, "command"); got != tc.want {
			t.Errorf("receipt %s accepted=%t, want %t", tc.state, got, tc.want)
		}
		if acceptedBossReceipt(receipt, "other-command") {
			t.Errorf("receipt %s accepted for another command", tc.state)
		}
	}
}
