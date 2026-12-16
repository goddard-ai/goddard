package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCodexFileChangeProjection(t *testing.T) {
	raw := json.RawMessage(`{"type":"fileChange","id":"patch","status":"completed","changes":[{"path":"src/app.rs","kind":{"type":"update","move_path":null},"diff":"@@ -1 +1,2 @@\n-old\n+new\n+more"},{"path":"new.txt","kind":{"type":"add"},"diff":"first\nsecond"},{"path":"gone.txt","kind":{"type":"delete"},"diff":"one\ntwo\n"}]}`)
	activity, err := codexFileChangeActivity(raw, true)
	if err != nil || activity["title"] != "File Change" || activity["kind"] != "fileChange" || activity["source_id"] != "patch" {
		t.Fatalf("activity: %+v %v", activity, err)
	}
	rows := activity["file_changes"].([]map[string]any)
	for i, expected := range []struct {
		path, status, diff string
		add, del           uint64
	}{
		{"src/app.rs", "modified", "@@ -1 +1,2 @@\n-old\n+new\n+more\n", 2, 1},
		{"new.txt", "added", "@@ -0,0 +1,2 @@\n+first\n+second\n", 2, 0},
		{"gone.txt", "deleted", "@@ -1,2 +0,0 @@\n-one\n-two\n", 0, 2},
	} {
		row := rows[i]
		if row["path"] != expected.path || row["status"] != expected.status || row["diff"] != expected.diff || row["additions"] != expected.add || row["deletions"] != expected.del {
			t.Fatalf("row %d: %+v", i, row)
		}
	}
	if !strings.Contains(activity["arguments"].(string), `"src/app.rs"`) {
		t.Fatalf("arguments lost: %+v", activity)
	}
	if _, err = codexFileChangeActivity(json.RawMessage(`{"type":"fileChange","changes":[{"path":"x","unrecognized_metadata":[]}]}`), true); err == nil {
		t.Fatal("unsupported diff metadata was accepted")
	}
}

func TestCodexFileDiffCountsPastDisplayLimit(t *testing.T) {
	diff := "@@ -1 +1 @@\n" + strings.Repeat("+new\n", 1001) + "-old\n"
	body, added, removed, present := codexFileDiff(diff, "modified")
	if !present || added != 1001 || removed != 1 || strings.Count(body, "\n") != 1000 {
		t.Fatalf("diff: added=%d removed=%d lines=%d", added, removed, strings.Count(body, "\n"))
	}
}

func TestCodexFileChangeContentAndDiffAliases(t *testing.T) {
	raw := json.RawMessage(`{"type":"fileChange","changes":[{"path":"created","type":"add","content":"first\nsecond","diff":"ignored"},{"path":"edited","kind":{"type":"update"},"unifiedDiff":"@@ -1 +1 @@\n-old\n+new"},{"path":"written","content":"new content"}]}`)
	activity, err := codexFileChangeActivity(raw, true)
	if err != nil {
		t.Fatal(err)
	}
	rows := activity["file_changes"].([]map[string]any)
	if len(rows) != 3 || rows[0]["status"] != "added" || rows[0]["diff"] != "@@ -0,0 +1,2 @@\n+first\n+second\n" || rows[1]["diff"] != "@@ -1 +1 @@\n-old\n+new\n" || rows[2]["status"] != nil || rows[2]["diff"] != "@@ -0,0 +1,1 @@\n+new content\n" {
		t.Fatalf("unexpected file changes: %+v", rows)
	}
}

func TestCodexStructuredPatchProjection(t *testing.T) {
	raw := json.RawMessage(`{"type":"fileChange","changes":[{"path":"src/file","kind":"update","oldString":"old","newString":"new","diff":"ignored","structuredPatch":[{"oldStart":4,"oldLines":2,"new_start":5,"new_lines":2,"lines":[" context","-old","+new"]}]}]}`)
	activity, err := codexFileChangeActivity(raw, true)
	if err != nil {
		t.Fatal(err)
	}
	row := activity["file_changes"].([]map[string]any)[0]
	if row["diff"] != "@@ -4,2 +5,2 @@\n context\n-old\n+new\n" || row["additions"] != uint64(1) || row["deletions"] != uint64(1) {
		t.Fatalf("unexpected patch: %+v", row)
	}
}

func TestCodexStructuredPatchCountsPastDisplayLimit(t *testing.T) {
	lines := make([]any, 1002)
	for i := range lines {
		lines[i] = "+new"
	}
	lines[1001] = "-old"
	body, added, removed, present := codexStructuredPatch([]any{map[string]any{"lines": lines}})
	if !present || added != 1001 || removed != 1 || strings.Count(body, "\n") != 1001 {
		t.Fatal("structured diff counts or display limit differ")
	}
}

func TestStructuredPatchReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"patch","type":"fileChange","changes":[{"path":"file","structuredPatch":[{"oldStart":7,"lines":["-old","+new"]}]}]}}}}}`)}
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, events, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, state)
	if err != nil || !strings.Contains(string(session["transcript_blocks"]), `@@ -7,2 +1,2 @@\n-old\n+new\n`) {
		t.Fatalf("structured patch transcript was not projected: %v", err)
	}
}

func TestCodexReplacementFencesAmbiguityAndExcessiveWork(t *testing.T) {
	if _, _, _, _, err := codexReplacementDiff("a\nb", "b\na"); err == nil {
		t.Fatal("ambiguous alignment accepted")
	}
	large := strings.Repeat("line\n", 1001)
	if _, _, _, _, err := codexReplacementDiff(large, strings.Repeat("other\n", 1001)); err == nil {
		t.Fatal("oversized diff accepted")
	}
}
