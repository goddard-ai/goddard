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
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestHistoryMessageSearchMatchesRust(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	execSQL := func(q string, args ...any) {
		t.Helper()
		if _, err := db.Exec(q, args...); err != nil {
			t.Fatal(err)
		}
	}
	const second = "00000000-0000-4000-8000-000000000097"
	const third = "00000000-0000-4000-8000-000000000098"
	for _, row := range []struct {
		id, title string
		updated   int
	}{{second, "Title zed", 30}, {third, "No match", 20}} {
		execSQL(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, row.id, fixtureProject, row.title, "codex", "idle", 1, row.updated)
	}
	for i, row := range []struct {
		task, role, content string
		hidden, streaming   int
		created             int
	}{
		{fixtureID, "user", "zed sync", 0, 0, 10}, {fixtureID, "assistant", strings.Repeat("p ", 100) + "zed highlights sync" + strings.Repeat(" q", 200), 0, 0, 11},
		{fixtureID, "user", "zed hidden highlights sync", 1, 0, 12}, {fixtureID, "user", "zed streaming highlights sync", 0, 1, 13},
		{second, "user", "ordinary excerpt", 0, 0, 14}, {third, "assistant", "zed", 0, 0, 15}, {third, "user", "sync", 0, 0, 16},
	} {
		id := fmt.Sprintf("20000000-0000-4000-8000-%012d", i+1)
		execSQL(`INSERT INTO messages(id,session_id,position,role,content,created_at,streaming,hidden) VALUES(?,?,?,?,?,?,?,?)`, id, row.task, 10+i, row.role, row.content, row.created, row.streaming, row.hidden)
	}
	ids := []string{fixtureID, second, third}
	rows, total, err := searchHistoryMessages(context.Background(), db, []string{"zed", "highlights", "sync"}, nil, nil, 20, 0, ids)
	if err != nil || total != 3 || len(rows) != 3 || rows[0].SessionID != fixtureID || rows[2].SessionID != second || rows[2].ExcerptMatched || !rows[2].TitleMatched {
		t.Fatalf("ranking/title-only: %+v total=%d err=%v", rows, total, err)
	}
	oracle := os.Getenv("GODDARD_AGENT_HISTORY_ORACLE")
	if oracle == "" {
		t.Log("Rust parity skipped: GODDARD_AGENT_HISTORY_ORACLE not set")
		return
	}
	snapshot := filepath.Join(t.TempDir(), "history.db")
	execSQL(`VACUUM INTO ?`, snapshot)
	ten := uint64(10)
	fifteen := uint64(15)
	for _, tc := range []struct {
		terms         []string
		after, before *uint64
		limit, offset uint64
		ids           []string
	}{
		{[]string{"zed", "highlights", "sync"}, nil, nil, 20, 0, ids}, {[]string{"zed"}, nil, nil, 1, 1, ids}, {[]string{"zed"}, nil, nil, 1, 99, ids},
		{[]string{}, nil, nil, 20, 0, ids}, {[]string{"zed"}, &ten, &fifteen, 20, 0, ids}, {[]string{"missing"}, nil, nil, 20, 0, ids}, {[]string{"zed"}, nil, nil, 20, 0, []string{fixtureID}},
	} {
		input, _ := json.Marshal(map[string]any{"path": snapshot, "terms": tc.terms, "after": tc.after, "before": tc.before, "limit": tc.limit, "offset": tc.offset, "ids": tc.ids})
		cmd := exec.CommandContext(t.Context(), oracle)
		cmd.Stdin = bytes.NewReader(input)
		output, err := cmd.Output()
		if err != nil {
			t.Fatalf("Rust oracle: %v", err)
		}
		var want struct {
			Rows  []historyMessage `json:"rows"`
			Total uint64           `json:"total"`
		}
		if err = json.Unmarshal(output, &want); err != nil {
			t.Fatal(err)
		}
		got, count, err := searchHistoryMessages(context.Background(), db, tc.terms, tc.after, tc.before, tc.limit, tc.offset, tc.ids)
		if err != nil {
			t.Fatal(err)
		}
		if count != want.Total || !reflect.DeepEqual(got, want.Rows) {
			t.Fatalf("terms %v page %d: Go=%+v/%d Rust=%+v/%d", tc.terms, tc.offset, got, count, want.Rows, want.Total)
		}
	}
}

func TestAgentHistoryScopeAndCoverage(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	const archived = "00000000-0000-4000-8000-000000000097"
	const foreignProject = "00000000-0000-4000-8000-000000000099"
	const foreign = "00000000-0000-4000-8000-000000000098"
	for _, args := range [][]any{{foreignProject, "Other", "/other", 1, 1}} {
		if _, err := db.Exec(`INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, args...); err != nil {
			t.Fatal(err)
		}
	}
	for _, row := range []struct {
		id, project string
		archive     any
	}{{archived, fixtureProject, 9}, {foreign, foreignProject, nil}} {
		if _, err := db.Exec(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,archived_at) VALUES(?,?,?,?,?,?,?,?)`, row.id, row.project, "Search", "codex", "idle", 1, 9, row.archive); err != nil {
			t.Fatal(err)
		}
		id := "10000000-0000-4000-8000-" + row.id[len(row.id)-12:]
		if _, err := db.Exec(`INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, id, row.id, 0, "user", "visible history", 5, 0); err != nil {
			t.Fatal(err)
		}
	}
	live, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	enabled := false
	b := AgentHistoryBackend{DB: db, Sessions: live, ToolsEnabled: func() bool { return enabled }}
	search := func(command map[string]any) (map[string]any, error) {
		t.Helper()
		command["type"] = "agentHistorySearch"
		raw, _ := json.Marshal(command)
		out, err := b.Handle(context.Background(), transport.Request{SessionID: fixtureID, Command: raw}, fixtureID)
		if err != nil {
			return nil, err
		}
		var response struct {
			Payload struct {
				Result map[string]any `json:"result"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(out, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Result, nil
	}
	if _, err := search(map[string]any{"query": "visible"}); err == nil {
		t.Fatal("disabled tools accepted")
	}
	enabled = true
	result, err := search(map[string]any{"query": "visible"})
	if err != nil {
		t.Fatal(err)
	}
	hits := result["hits"].([]any)
	coverage := result["coverage"].(map[string]any)
	if len(hits) != 2 || coverage["sourcesScanned"] != float64(2) || coverage["sourcesMatched"] != float64(2) {
		t.Fatalf("scope: %+v", result)
	}
	for _, hit := range hits {
		if hit.(map[string]any)["taskId"] == foreign {
			t.Fatal("foreign result")
		}
	}
	result, err = search(map[string]any{"query": "visible", "limit": 1})
	if err != nil {
		t.Fatal(err)
	}
	coverage = result["coverage"].(map[string]any)
	if coverage["truncated"] != true || coverage["nextOffset"] != float64(1) {
		t.Fatalf("pagination: %+v", coverage)
	}
	for _, command := range []map[string]any{{"query": "visible", "project": "Other"}, {"query": ""}, {"query": "visible", "limit": 0}, {"query": "visible", "after": "2020-01-02", "before": "2020-01-01"}, {"query": "visible", "person": "Boss"}} {
		if _, err = search(command); err == nil {
			t.Fatalf("accepted invalid or unsupported command: %+v", command)
		}
	}
	row, err := live.Get(archived)
	if err != nil {
		t.Fatal(err)
	}
	row["boss_managed"] = json.RawMessage(`true`)
	if err = live.Put(row); err != nil {
		t.Fatal(err)
	}
	result, err = search(map[string]any{"query": "visible"})
	if err != nil {
		t.Fatal(err)
	}
	hits = result["hits"].([]any)
	if len(hits) != 1 || hits[0].(map[string]any)["taskId"] != fixtureID || result["coverage"].(map[string]any)["excludedByAccess"] != float64(1) {
		t.Fatal("ordinary task did not exclude managed history")
	}
	roster := fmt.Sprintf(`{"identity":{"id":"%s","name":"Casey"},"employees":[
 {"sessionId":"%s","identity":{"name":"Manager"}},
 {"sessionId":"%s","identity":{"name":"Reviewer"},"supervisorId":"%s","jobTitle":"Review","state":"expired"}],
 "retiredEmployees":[{"sessionId":"%s","identity":{"name":"Reviewer Two"},"state":"expired"}]}`, foreignProject, fixtureID, archived, fixtureID, foreign)
	if _, err := boss.SaveSnapshot(t.Context(), db, nil, json.RawMessage(roster)); err != nil {
		t.Fatal(err)
	}
	result, err = search(map[string]any{"query": "visible", "person": "review", "kind": "employee"})
	if err != nil {
		t.Fatal(err)
	}
	hits = result["hits"].([]any)
	if len(hits) != 1 || result["coverage"].(map[string]any)["excludedByAccess"] != float64(1) {
		t.Fatal("employee scope included retired record")
	}
	hit := hits[0].(map[string]any)
	if hit["person"] != "Reviewer" || hit["jobTitle"] != "Review" || hit["employeeExpired"] != true || hit["archived"] != true {
		t.Fatal("archived employee attribution lost")
	}
	if _, err := b.search(t.Context(), json.RawMessage(`{"type":"historySearch","query":"visible"}`), fixtureID, "", true); err == nil {
		t.Fatal("employee obtained global Boss history")
	}
	raw, err := b.search(t.Context(), json.RawMessage(`{"type":"historySearch","query":"visible","person":"Reviewer Two"}`), "", "", true)
	if err != nil || !strings.Contains(string(raw), foreign) {
		t.Fatalf("human could not find retired employee: %v", err)
	}

	// The first settings check occurs after reading the supervisor grant.
	// Revoke it before the scan and require the release check to catch it.
	calls := 0
	b.ToolsEnabled = func() bool {
		calls++
		if calls == 1 {
			_, rev, err := boss.ReadSnapshot(t.Context(), db)
			if err != nil {
				t.Fatal(err)
			}
			next := strings.Replace(roster, `"supervisorId":"`+fixtureID+`"`, `"supervisorId":"`+foreign+`"`, 1)
			if _, err := boss.SaveSnapshot(t.Context(), db, &rev, json.RawMessage(next)); err != nil {
				t.Fatal(err)
			}
		}
		return true
	}
	if _, err := search(map[string]any{"query": "visible", "person": "Reviewer"}); err == nil || !strings.Contains(err.Error(), "scope changed") {
		t.Fatalf("revoked supervision leaked history: %v", err)
	}
}
