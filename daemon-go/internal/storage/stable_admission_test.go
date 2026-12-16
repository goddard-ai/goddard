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
