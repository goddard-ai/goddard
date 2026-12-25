package storage

import (
	"strings"
	"testing"
)

func TestAgentPromptEnvelopeUsesCurrentSenderIdentity(t *testing.T) {
	const target = "10000000-0000-4000-8000-000000000001"
	const sender = "10000000-0000-4000-8000-000000000002"
	for _, tc := range []struct {
		name, title, autoTitle, side, want string
		exists                             bool
	}{
		{name: "renamed task", title: "  Changed\n title  ", exists: true, want: `the agent of another Goddard task "Changed title"`},
		{name: "automatic title", title: "New task", autoTitle: "  Generated title ", exists: true, want: `the agent of another Goddard task "Generated title"`},
		{name: "default title", title: "", exists: true, want: `the agent of another Goddard task "New task"`},
		{name: "side chat", title: "Side", side: target, exists: true, want: `your side chat "Side"`},
		{name: "removed sender", want: `the agent of another Goddard task (task id`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got := agentPromptEnvelope(target, agentPromptSenderEvidence{id: sender, exists: tc.exists, title: tc.title, autoTitle: tc.autoTitle, sideChat: tc.side}, "hello")
			if !strings.Contains(got, tc.want) || !strings.Contains(got, "goddard-agent prompt "+sender+" --text '<reply>'") || !strings.HasSuffix(got, "\n\nhello") {
				t.Fatalf("unexpected attributed input: %q", got)
			}
		})
	}
}
