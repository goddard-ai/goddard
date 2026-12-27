package backend

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestRouteRecordsMatchRust(t *testing.T) {
	path := filepath.Join(t.TempDir(), "logs", "eval-decisions.jsonl")
	b := &CandidateSettingsBackend{EvalLogPath: path}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	target := map[string]string{"provider": "openCode2", "model": "example", "effort": "high"}
	for i, cmd := range []map[string]any{
		{"type": "recordRouteOverride", "sessionId": fixtureID, "target": target},
		{"type": "recordRouteClass", "sessionId": fixtureID, "target": target, "class": "demanding", "providerMap": true},
		{"type": "recordRouteClass", "sessionId": fixtureID, "target": target, "class": "medium", "providerMap": false},
		{"type": "loadEvalUsage"},
	} {
		got, want := request(goClient, 4200+i, cmd), request(rustClient, 4200+i, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("route record %d: Go=%v Rust=%v", i, got, want)
		}
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	lines := bytes.Split(bytes.TrimSpace(data), []byte{'\n'})
	if len(lines) != 3 {
		t.Fatalf("got %d route records", len(lines))
	}
	for i, line := range lines {
		var row map[string]any
		if json.Unmarshal(line, &row) != nil || row["resolvedProvider"] != "openCode" || row["reason"] != []string{"user-override", "provider-class-map", "global-class-map"}[i] || (i == 0) != (row["resolvedEffort"] == nil) {
			t.Fatalf("bad record: %s", line)
		}
	}
}
func TestRouteRecordBestEffortAndTrim(t *testing.T) {
	path := filepath.Join(t.TempDir(), "log")
	if err := appendDecision(path, []byte("aaa\nbbb\nccc\nddd\n"), 15); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil || string(data) != "ddd\n" {
		t.Fatalf("trim: %q %v", data, err)
	}
	b := &CandidateSettingsBackend{EvalLogPath: filepath.Join(path, "invalid")}
	raw, _ := json.Marshal(map[string]any{"type": "recordRouteOverride", "sessionId": fixtureID, "target": map[string]any{"provider": "codex"}})
	req := transport.Request{Command: raw}
	if _, err := b.Handle(t.Context(), req, fixtureID); err == nil {
		t.Fatal("agent route record allowed")
	}
	if _, err := b.Handle(t.Context(), req, ""); err != nil {
		t.Fatal(err)
	}
}
