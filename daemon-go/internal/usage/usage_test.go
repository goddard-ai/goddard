package usage

import (
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestForkUsage(t *testing.T) {
	for _, tc := range []struct {
		name, headers string
		second        int
		want          int
	}{
		{"child header", "parent,child", 0, 1}, {"gap", "parent", 1, 1}, {"copied", "parent", 0, 0}, {"no replay", "", 0, 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var data strings.Builder
			fmt.Fprintln(&data, `{"type":"session_meta","payload":{"id":"child","source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}}`)
			fmt.Fprintln(&data, `{"type":"turn_context","payload":{"model":"test"}}`)
			if tc.headers != "" {
				for _, id := range strings.Split(tc.headers, ",") {
					fmt.Fprintf(&data, `{"timestamp":"2026-11-12T01:00:00Z","type":"session_meta","payload":{"id":%q}}`+"\n", id)
					if id == "parent" {
						fmt.Fprintln(&data, `{"timestamp":"2026-11-12T01:00:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":8}}}}`)
					}
				}
			}
			fmt.Fprintf(&data, `{"timestamp":"2026-11-12T01:00:0%dZ","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":4,"cached_input_tokens":3,"cache_write_input_tokens":2,"output_tokens":2,"reasoning_output_tokens":9}}}}`, tc.second)
			path := filepath.Join(t.TempDir(), "fork.jsonl")
			if err := os.WriteFile(path, []byte(data.String()), 0600); err != nil {
				t.Fatal(err)
			}
			records, err := readTranscript(t.Context(), path, "codex")
			if err != nil || len(records) != tc.want {
				t.Fatalf("%v %v", records, err)
			}
			if tc.want == 1 && (records[0].session != "child" || records[0].tokens != (totals{Cached: 3, Creation: 2, Output: 2, Reasoning: 2})) {
				t.Fatal(records)
			}
		})
	}
}

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestPriceRefreshAndFallback(t *testing.T) {
	path := filepath.Join(t.TempDir(), "usage-model-rates.json")
	calls := 0
	client := &http.Client{Transport: roundTrip(func(req *http.Request) (*http.Response, error) {
		calls++
		if req.URL.String() != ratesURL || req.Header.Get("Accept") != "application/json" {
			t.Fatal("unexpected rates request")
		}
		if calls > 1 {
			return nil, fmt.Errorf("offline")
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(`{"provider/Test":{"input_cost_per_token":1,"output_cost_per_token":2,"cache_read_input_token_cost":0.25},"opus":{"input_cost_per_token":1,"output_cost_per_token":2}}`))}, nil
	})}
	for i, want := range []string{"fresh", "cached", "cached", "unavailable"} {
		if i == 2 {
			cache := readCache(path)
			cache.Fetched = 0
			cache.save(path)
		}
		if i == 3 {
			path += ".missing"
		}
		table, status := loadRates(t.Context(), path, client)
		if status != want {
			t.Fatalf("step %d got %s", i, status)
		}
		if i < 3 && table["test"] != (rate{1, 2, 0.25, 1}) {
			t.Fatalf("bad rates %v", table)
		}
		if _, ok := table.lookup("OPUS"); ok {
			t.Fatal("priced a family name")
		}
	}
	if calls != 3 {
		t.Fatal(calls)
	}
}

func TestUsageBounds(t *testing.T) {
	today := time.Date(2024, 3, 12, 16, 0, 0, 0, time.Local)
	for raw, want := range map[string]string{`"lastMonth"`: "2024-02-01", `{"months":3}`: "2024-01-01", `{"trailingDays":0}`: "2024-03-12", `{"trailingDays":13}`: "2024-02-29"} {
		start, _, err := bounds([]byte(raw), today)
		if err != nil || start.Format(time.DateOnly) != want {
			t.Fatal(raw, start, err)
		}
	}
	for _, raw := range []string{`{"months":null}`, `{"trailingDays":-1}`, `"year"`, `{"months":2,"trailingDays":1}`} {
		if _, _, err := bounds([]byte(raw), today); err == nil {
			t.Fatal(raw)
		}
	}
}

func TestScanRefreshesChangedFilesAndDropsRemovedFiles(t *testing.T) {
	root := t.TempDir()
	t.Setenv("CLAUDE_CONFIG_DIR", root)
	t.Setenv("CODEX_HOME", root)
	rateCache{time.Now().UnixMilli(), rates{"test": rate{1, 2, 1, 1}}}.save(filepath.Join(root, "usage-model-rates.json"))
	dir := filepath.Join(root, "projects")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "sample.jsonl")
	line := fmt.Sprintf(`{"timestamp":%q,"type":"assistant","message":{"model":"test","usage":{"input_tokens":1}}}`+"\n", time.Now().Format(time.RFC3339))
	scanner := Scanner{DataDir: root}
	for _, n := range []int{1, 1, 2, 0} {
		if n == 0 {
			if err := os.Remove(path); err != nil {
				t.Fatal(err)
			}
		} else if len(scanner.cache) == 0 || n == 2 {
			if err := os.WriteFile(path, []byte(strings.Repeat(line, n)), 0600); err != nil {
				t.Fatal(err)
			}
		}
		result, err := scanner.Scan(t.Context(), []byte(`{"trailingDays":2}`), nil)
		if err != nil || result["records"] != n || len(scanner.cache) != min(1, n) {
			t.Fatalf("expected %d records: %v %v", n, result, err)
		}
	}
}
