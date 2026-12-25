package boss

import (
	"os"
	"strings"
	"testing"
)

func TestRotationJournalSharedFixture(t *testing.T) {
	data, err := os.ReadFile("../../testdata/boss_rotation.json")
	if err != nil {
		t.Fatal(err)
	}
	fixture := string(data)
	journal, err := parsePromptRotationJournal(data)
	if err != nil || !journal.coordinatorCheckSafe {
		t.Fatalf("valid shared journal rejected: %v", err)
	}
	if _, ok := journal.retired["10000000-0000-4000-8000-000000000001"]; !ok {
		t.Fatal("retired Boss identity was not retained")
	}
	for _, bad := range []struct{ name, old, replacement string }{
		{"wrong mode", `"mode": "bestEffort"`, `"mode": "other"`},
		{"wrong diagnostic", `"failedAttempts": 0`, `"failedAttempts": null`},
		{"wrong guard", `"compactionFloor":100`, `"compactionFloor":"100"`},
		{"bad stage", `"stage":"intentPersisted"`, `"stage":"other"`},
		{"bad qualification", `"reason":"no contract"`, `"reason":null`},
		{"bad signal", `"origin":"providerAutonomous"`, `"origin":"invalid"`},
		{"bad incident", `"generation":5,"stage":"started"`, `"generation":-1,"stage":"started"`},
	} {
		modified := strings.Replace(fixture, bad.old, bad.replacement, 1)
		if modified == fixture {
			t.Fatalf("%s did not change the fixture", bad.name)
		}
		if _, err := parsePromptRotationJournal([]byte(modified)); err == nil {
			t.Fatalf("%s was accepted", bad.name)
		}
	}
}
