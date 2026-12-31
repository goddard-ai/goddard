package backend

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestEmployeeComposerRequiresHumanAndViewedSession(t *testing.T) {
	calls := 0
	b := BossControlBackend{Enabled: func(context.Context) bool { return true }, Composer: func(_ context.Context, target, id, prompt, delivery string) error {
		calls++
		if target != fixtureID || prompt != "follow-up" || delivery != "queue" {
			t.Fatal("wrong composer dispatch")
		}
		return nil
	}}
	req := transport.Request{Command: json.RawMessage(`{"type":"employeeComposerPrompt","viewedEmployeeId":"` + fixtureID + `","submissionId":"30000000-0000-4000-8000-000000000009","prompt":"follow-up","delivery":"queue"}`)}
	req.SessionID = "30000000-0000-4000-8000-000000000007"
	if _, err := b.Handle(t.Context(), req, ""); err == nil {
		t.Fatal("cross-session send accepted")
	}
	req.SessionID = fixtureID
	if _, err := b.Handle(t.Context(), req, fixtureID); err == nil {
		t.Fatal("agent send accepted")
	}
	raw, err := b.Handle(t.Context(), req, "")
	if err != nil || calls != 1 || string(raw) != `{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}` {
		t.Fatal("invalid receipt", err)
	}
}

func TestBossControlPersona(t *testing.T) {
	calls := 0
	b := BossControlBackend{Enabled: func(context.Context) bool { return true }, SetPersona: func(_ context.Context, caller, task string, id *string) error {
		if caller != "supervisor" || task != fixtureID || (calls == 0 && (id == nil || *id != fixtureID)) || (calls > 0 && id != nil) {
			t.Fatal("incorrect persona request")
		}
		calls++
		return nil
	}}
	for _, field := range []string{`,"personaId":"` + fixtureID + `"`, `,"personaId":null`, "", `,"personaId":"bad"`, `,"permissions":{}`} {
		req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"control","sessionId":"` + fixtureID + `","action":{"type":"setPersona"` + field + `}}}`)}
		_, err := b.Handle(t.Context(), req, "supervisor")
		if (field == `,"personaId":"bad"` || field == `,"permissions":{}`) != (err != nil) {
			t.Fatal(field, err)
		}
	}
	if calls != 3 {
		t.Fatal(calls)
	}
}

func TestSummonGrantFingerprintPreservesNullOverrides(t *testing.T) {
	for _, item := range []string{`{"computerUse":false}`, `{"computerUse":false,"integrationIds":null}`} {
		input, err := decodeBossSummon(json.RawMessage(`{"type":"summon","jobTitle":"review","project":"/repo","prompt":"work","workGoal":"actor","permissions":` + item + `}`))
		if err != nil {
			t.Fatal(err)
		}
		if string(input.Permissions) != `{"bucketIds":null,"computerUse":false,"integrationIds":null,"summonEmployees":null}` {
			t.Fatal(string(input.Permissions))
		}
	}
	for _, item := range []string{`{"computerUse":false,"computerUse":true}`, `{"unknown":false}`, `{"integrationIds":[null]}`, `{"computerUse":1}`} {
		if _, err := normalizePermissionOverrides(json.RawMessage(item)); err == nil {
			t.Fatal("invalid override accepted", item)
		}
	}
}

func TestBossControlModelIgnoresLegacyInterrupt(t *testing.T) {
	calls := 0
	b := BossControlBackend{Enabled: func(context.Context) bool { return true }, SetModel: func(_ context.Context, caller, task, provider, model string, effort *string) error {
		if caller != "supervisor" || task != fixtureID || provider != "codex" || model != "gpt-5.5" {
			t.Fatal("model selection changed")
		}
		if calls == 0 && effort != nil || calls == 1 && (effort == nil || *effort != "high") {
			t.Fatal("wrong reasoning effort")
		}
		calls++
		return nil
	}}
	for _, fields := range []string{`"interrupt":true`, `"interrupt":false,"reasoningEffort":"high"`} {
		req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"control","sessionId":"` + fixtureID + `","action":{"type":"setModel","provider":"codex","model":"gpt-5.5",` + fields + `}}}`)}
		if _, err := b.Handle(t.Context(), req, "supervisor"); err != nil {
			t.Fatal(err)
		}
	}
	if calls != 2 {
		t.Fatal(calls)
	}
}
