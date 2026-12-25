package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"sort"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAgentSearchScopeAndRustParity(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	const otherProject = "00000000-0000-4000-8000-000000000099"
	const otherTask = "00000000-0000-4000-8000-000000000098"
	const archivedTask = "00000000-0000-4000-8000-000000000097"
	execSQL := func(q string, args ...any) {
		t.Helper()
		if _, err := db.Exec(q, args...); err != nil {
			t.Fatal(err)
		}
	}
	execSQL(`INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, otherProject, "Other", "/other", 1, 1)
	for _, row := range []struct {
		id, project, status string
		archived            any
	}{{otherTask, otherProject, "idle", nil}, {archivedTask, fixtureProject, "working", 9}} {
		execSQL(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,archived_at) VALUES(?,?,?,?,?,?,?,?)`, row.id, row.project, "More", "codex", row.status, 1, 8, row.archived)
	}
	for i, row := range []struct {
		task, role, content string
		hidden, streaming   int
		turn                any
	}{
		{fixtureID, "user", "a visible needle target", 0, 0, "00000000-0000-4000-8000-000000000009"},
		{fixtureID, "assistant", strings.Repeat("界 ", 90) + "needle target" + strings.Repeat(" text", 90), 0, 0, nil},
		{fixtureID, "user", "secret needle target", 1, 0, nil}, {fixtureID, "user", "streaming needle target", 0, 1, nil},
		{otherTask, "user", "foreign needle target", 0, 0, nil}, {archivedTask, "user", "archived needle target", 0, 0, nil},
		{fixtureID, "user", "100%_literal", 0, 0, nil},
	} {
		id := fmt.Sprintf("10000000-0000-4000-8000-%012d", i+1)
		execSQL(`INSERT INTO messages(id,session_id,turn_id,position,role,content,created_at,streaming,hidden) VALUES(?,?,?,?,?,?,?,?,?)`, id, row.task, row.turn, 10+i, row.role, row.content, 10+i, row.streaming, row.hidden)
	}
	live, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	enabled := false
	b := AgentSearchBackend{DB: db, Sessions: live, ToolsEnabled: func() bool { return enabled }}
	search := func(query string, last any) ([]agentSearchHit, error) {
		t.Helper()
		raw, _ := json.Marshal(map[string]any{"type": "agentSearchSessions", "query": query, "lastTurns": last})
		out, err := b.Handle(context.Background(), transport.Request{SessionID: fixtureID, Command: raw}, fixtureID)
		if err != nil {
			return nil, err
		}
		var result struct {
			Payload struct {
				Hits []agentSearchHit `json:"hits"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(out, &result); err != nil {
			t.Fatal(err)
		}
		return result.Payload.Hits, nil
	}
	if _, err := search("needle", nil); err == nil {
		t.Fatal("disabled search accepted")
	}
	enabled = true
	hits, err := search("needle", nil)
	if err != nil || len(hits) != 1 || hits[0].TaskID != fixtureID || strings.Contains(hits[0].Snippet, "secret") {
		t.Fatalf("project isolation: %+v %v", hits, err)
	}
	hits, err = search("archived:any needle", nil)
	if err != nil || len(hits) != 2 {
		t.Fatalf("archive filter: %+v %v", hits, err)
	}
	hits, err = search("archived:true status:working needle", nil)
	if err != nil || len(hits) != 1 || hits[0].TaskID != archivedTask {
		t.Fatalf("status/archive filter: %+v %v", hits, err)
	}
	if _, err = search("project:Other needle", nil); err == nil {
		t.Fatal("foreign project filter accepted")
	}
	hits, err = search("needle", uint64(0))
	if err != nil || len(hits) != 0 {
		t.Fatalf("zero turns: %+v %v", hits, err)
	}
	oracle := os.Getenv("GODDARD_AGENT_SEARCH_ORACLE")
	if oracle == "" {
		t.Log("Rust parity skipped: GODDARD_AGENT_SEARCH_ORACLE not set")
		return
	}
	snapshot := filepath.Join(t.TempDir(), "search.db")
	execSQL(`VACUUM INTO ?`, snapshot)
	ids := []string{fixtureID, otherTask, archivedTask}
	type oracleHit struct {
		SessionID string `json:"session_id"`
		MessageID string `json:"message_id"`
		Source    string `json:"source"`
		Snippet   string `json:"snippet"`
		Relevance int64  `json:"relevance"`
		Updated   int64  `json:"session_updated_at"`
	}
	one := uint64(1)
	zero := uint64(0)
	for _, tc := range []struct {
		query, scope string
		last         *uint64
	}{{"needle", "active", nil}, {"needle target", "any", nil}, {`"needle target"`, "any", nil}, {"100%_literal", "any", nil}, {"status:idle", "any", nil}, {"visible", "active", &one}, {"needle", "any", &zero}, {"missing", "any", nil}} {
		input, _ := json.Marshal(map[string]any{"path": snapshot, "query": tc.query, "scope": tc.scope, "ids": ids, "last_turns": tc.last})
		cmd := exec.CommandContext(t.Context(), oracle)
		cmd.Stdin = bytes.NewReader(input)
		output, err := cmd.Output()
		if err != nil {
			t.Fatalf("Rust oracle %q: %v", tc.query, err)
		}
		var want []oracleHit
		if err = json.Unmarshal(output, &want); err != nil {
			t.Fatal(err)
		}
		q := parseAgentSearch(tc.query)
		q.scope = tc.scope
		candidates, err := searchAgentMessages(context.Background(), db, q, ids, tc.last)
		if err != nil {
			t.Fatal(err)
		}
		sort.Slice(candidates, func(i, j int) bool {
			a, b := candidates[i], candidates[j]
			if a.score != b.score {
				return a.score > b.score
			}
			if a.rank != b.rank {
				return a.rank < b.rank
			}
			if a.updated != b.updated {
				return a.updated > b.updated
			}
			return a.hit.TaskID < b.hit.TaskID
		})
		got := make([]oracleHit, 0, len(candidates))
		for _, c := range candidates {
			got = append(got, oracleHit{c.hit.TaskID, c.hit.MessageID, c.hit.Source, c.hit.Snippet, c.score, c.updated})
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("search %q: Go=%+v Rust=%+v", tc.query, got, want)
		}
	}
}
