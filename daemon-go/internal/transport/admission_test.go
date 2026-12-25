package transport

import (
	"strings"
	"testing"
)

type testCredentials struct{ calls []string }

func (c *testCredentials) Paired(token string) bool {
	c.calls = append(c.calls, "paired")
	return token == "paired" || token == "both"
}
func (c *testCredentials) AgentTask(token string) (string, bool) {
	c.calls = append(c.calls, "agent")
	if token == "agent" || token == "both" {
		return "task-id", true
	}
	return "", false
}

func TestHelloAdmission(t *testing.T) {
	cursor := []ReplayCursor{{SessionID: "session", RuntimeID: "runtime", Epoch: "epoch", Sequence: 7}}
	for _, tt := range []struct {
		name, token, agent string
		version            uint32
		primary, replay    bool
		rejection, calls   string
	}{
		{"primary", "master", "", 21, true, true, "", ""},
		{"paired", "paired", "", 21, false, true, "", "paired"},
		{"agent cannot replay", "agent", "task-id", 21, false, false, "", "paired,agent"},
		{"paired precedes agent", "both", "", 21, false, true, "", "paired"},
		{"unknown credential", "bad", "", 21, false, false, "authentication failed", "paired,agent"},
		{"version checked before credentials", "master", "", 22, false, false, "client protocol 22 does not match daemon protocol 21", ""},
	} {
		t.Run(tt.name, func(t *testing.T) {
			credentials := &testCredentials{}
			got, rejection := AdmitHello(Hello{ProtocolVersion: tt.version, Token: tt.token, ResumeFrom: cursor, HistoricalTranscriptInvalidation: true}, 21, "master", credentials)
			if tt.rejection == "" && rejection != nil {
				t.Fatalf("unexpected rejection: %+v", rejection)
			}
			if tt.rejection != "" && (rejection == nil || !strings.Contains(rejection.Message, tt.rejection)) {
				t.Fatalf("rejection = %+v", rejection)
			}
			if got.Primary != tt.primary || got.AgentTask != tt.agent || (len(got.ResumeFrom) != 0) != tt.replay {
				t.Fatalf("admission = %+v", got)
			}
			if rejection == nil && got.ReceivesEvents() != (tt.agent == "") {
				t.Fatal("incorrect event hub access")
			}
			if rejection == nil && got.HistoricalTranscriptInvalidation != (tt.agent == "") {
				t.Fatal("incorrect historical capability scope")
			}
			if strings.Join(credentials.calls, ",") != tt.calls {
				t.Fatalf("credential lookups = %v, want %s", credentials.calls, tt.calls)
			}
		})
	}
}
