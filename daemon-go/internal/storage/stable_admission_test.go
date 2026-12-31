package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestStableLaunchPolicyAndUnsupportedFeatures(t *testing.T) {
	for _, tc := range []struct{ mode, approval, sandbox string }{
		{"ask", "untrusted", "read-only"}, {"autoAcceptEdits", "on-request", "workspace-write"}, {"fullAccess", "never", "danger-full-access"},
	} {
		session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"` + tc.mode + `"`)}
		launch, err := stableLaunchPayload(StableAdmissionOptions{Provider: "codex", Mode: tc.mode, CWD: "/tmp/project", Binary: "/tmp/codex"}, session, SessionColumns{Provider: "codex"})
		if err != nil || !strings.Contains(string(launch), `"approvalPolicy":"`+tc.approval+`"`) || !strings.Contains(string(launch), `"sandbox":"`+tc.sandbox+`"`) {
			t.Fatalf("launch %s: %s %v", tc.mode, launch, err)
		}
	}
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
	base := StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: "/tmp/project"}
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err != nil {
		t.Fatal(err)
	}
	base.Agent = true
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err == nil {
		t.Fatal("unqualified agent ingress accepted")
	}
	base.Agent = false
	session["provider_cursor"] = json.RawMessage(`{"kind":"legacy"}`)
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err == nil {
		t.Fatal("legacy provider resume accepted")
	}
}

func TestStableLaunchRequiresRequestedConfigurationToMatchSavedTask(t *testing.T) {
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
	model, other := "model-a", "model-b"
	opts := StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: "/tmp", Model: &model, ValidateConfiguration: true}
	columns := SessionColumns{Provider: "devin", Model: &model}
	if _, err := stableLaunchPayload(opts, session, columns); err != nil {
		t.Fatal(err)
	}
	columns.Model = &other
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("start silently replaced the requested model with the saved model")
	}
}

func TestPersistentCodexLaunchUsesDurableCursor(t *testing.T) {
	cursor := json.RawMessage(`{"provider":"codex","threadId":"durable"}`)
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "provider_cursor": cursor}
	opts := StableAdmissionOptions{Provider: "codex", Mode: "ask", CWD: "/tmp/project", Binary: "/tmp/codex", PersistentCodex: true, ResumeCursor: cursor}
	columns := SessionColumns{Provider: "codex"}
	launch, err := stableLaunchPayload(opts, session, columns)
	if err != nil || !strings.Contains(string(launch), `"persistent":true`) || !strings.Contains(string(launch), `"resumeThreadId":"durable"`) {
		t.Fatalf("persistent launch = %s, err %v", launch, err)
	}
	opts.ResumeCursor = json.RawMessage(`{"provider":"codex","threadId":"different"}`)
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("client cursor overrode the durable thread identity")
	}
	opts.ResumeCursor, opts.PersistentCodex = nil, false
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("resume attempted with an adapter that lacks persistent threads")
	}
}

func TestLaunchIgnoresOnlyValidForeignProviderCursors(t *testing.T) {
	old := json.RawMessage(`{"provider":"claude","sessionId":"previous"}`)
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "provider_cursor": old}
	opts := StableAdmissionOptions{Provider: "codex", PersistentCodex: true, Mode: "ask", CWD: "/tmp/project", Binary: "/tmp/codex", ResumeCursor: old}
	columns := SessionColumns{Provider: "codex"}
	launch, err := stableLaunchPayload(opts, session, columns)
	if err != nil || strings.Contains(string(launch), "resumeThreadId") || string(session["provider_cursor"]) != string(old) {
		t.Fatalf("foreign cursor launch %s: %v", launch, err)
	}
	opts.ResumeCursor = json.RawMessage(`{"provider":"codex","threadId":"substituted"}`)
	if _, err = stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("client supplied a thread without matching durable state")
	}
	session["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"durable","THREADID":"ignored"}`)
	opts.ResumeCursor = old
	launch, err = stableLaunchPayload(opts, session, columns)
	if err != nil || !strings.Contains(string(launch), `"resumeThreadId":"durable"`) {
		t.Fatalf("lost durable thread %s: %v", launch, err)
	}
	for _, invalid := range []string{`{"provider":"claude"}`, `{"provider":"codex","threadId":"other","threadId":"durable"}`, `{"provider":"unknown","sessionId":"x"}`} {
		opts.ResumeCursor = json.RawMessage(invalid)
		if _, err = stableLaunchPayload(opts, session, columns); err == nil {
			t.Errorf("accepted malformed cursor %s", invalid)
		}
	}
}
