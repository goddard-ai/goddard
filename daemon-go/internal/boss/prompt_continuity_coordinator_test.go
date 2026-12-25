package boss

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestPromptContinuityCoordinatorFixture(t *testing.T) {
	data, err := os.ReadFile("../../testdata/boss_continuity.json")
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "continuity.json")
	check := func(name, content string, want bool) {
		t.Helper()
		if err := os.WriteFile(path, []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
		ledger, err := LoadPromptContinuity(path)
		if (err == nil) != want {
			t.Fatalf("%s: error %v, want accepted=%v", name, err, want)
		}
		if want && (ledger.predecessor != "10000000-0000-4000-8000-000000000001" || ledger.successor != "10000000-0000-4000-8000-000000000002") {
			t.Fatalf("%s: freeze identities changed: %+v", name, ledger)
		}
	}
	fixture := string(data)
	check("shared Rust fixture", fixture, true)
	check("empty frozen content is structurally valid", strings.Replace(fixture, `"instructions":"instructions"`, `"instructions":""`, 1), true)
	check("unknown provider", strings.Replace(fixture, `"provider":"openCode2"`, `"provider":"other"`, 1), false)
	check("invalid lease state", strings.Replace(fixture, `"state":"Held"`, `"state":"held"`, 1), false)
	check("missing event array", strings.Replace(fixture, `"event_ids": ["10000000-0000-4000-8000-000000000003"],`, "", 1), false)
	check("invalid effect resolution", strings.Replace(fixture, `"resolution":null`, `"resolution":false`, 1), false)
	check("invalid startup operation", strings.Replace(fixture, `"operation_id":"10000000-0000-4000-8000-000000000007"`, `"operation_id":"bad"`, 1), false)
	check("altered binding field case", strings.Replace(fixture, `"identity_revision":"id"`, `"Identity_revision":"id"`, 1), false)
}
