package backend

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

func TestUsageHistoryMatchesRust(t *testing.T) {
	root := t.TempDir()
	t.Setenv("CLAUDE_CONFIG_DIR", root)
	t.Setenv("CODEX_HOME", root)
	write := func(path, data string) {
		path = filepath.Join(root, path)
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	now := time.Now()
	stamp := now.Format(time.RFC3339)
	write("usage-model-rates.json", fmt.Sprintf(`{"fetched_at_ms":%d,"rates":{"test":[1,2,0.5,1]}}`, now.UnixMilli()))
	claude := fmt.Sprintf(`{"type":"assistant","timestamp":%q,"sessionId":"s","cwd":"/repo/sub/a","requestId":"r","costUSD":4,"message":{"id":"a","model":"claude","usage":{"input_tokens":3,"cache_read_input_tokens":5,"output_tokens":2}}}`, stamp)
	write("projects/a.jsonl", claude+"\n"+claude)
	write("projects/b.jsonl", claude)
	write("sessions/c.jsonl", fmt.Sprintf(`{"type":"session_meta","payload":{"id":"s","cwd":"/repo2"}}
{"type":"turn_context","payload":{"model":"vendor/Test"}}
{"timestamp":%[1]q,"payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":8,"cached_input_tokens":2,"output_tokens":4,"reasoning_output_tokens":9}}}}
{"timestamp":%[1]q,"payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":8,"cached_input_tokens":2,"output_tokens":4,"reasoning_output_tokens":9}}}}`, stamp))
	b := &CandidateSettingsBackend{Usage: &usage.Scanner{DataDir: root}}
	goClient, rustClient := worktreeOracleClientsIn(t, b, root)
	request := nativeRequester(t)
	for i, window := range []any{map[string]int{"trailingDays": 7}, "lastMonth", "thisMonth", map[string]int{"months": 3}} {
		cmd := map[string]any{"type": "loadUsageHistory", "window": window, "projectRoots": []string{"/repo", "/repo/sub"}}
		got, want := request(goClient, 4350+i, cmd), request(rustClient, 4350+i, cmd)
		for _, p := range []map[string]any{got, want} {
			h := p["history"].(map[string]any)
			if h["scanDuration"] == nil || h["pricing"] != "cached" {
				t.Fatalf("missing duration or cached rates: %v", h)
			}
			delete(h, "scanDuration")
			if i == 0 && (h["records"] != float64(2) || h["totalTokens"] != float64(22) || h["costUsd"] != float64(19)) {
				t.Fatalf("unexpected totals: %v", h)
			}
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("%v Go=%v Rust=%v", window, got, want)
		}
	}
}
