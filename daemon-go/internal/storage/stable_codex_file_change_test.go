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
	if _, err = codexFileChangeActivity(json.RawMessage(`{"type":"fileChange","changes":[{"path":"x","structuredPatch":[]}]}`), true); err == nil {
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
