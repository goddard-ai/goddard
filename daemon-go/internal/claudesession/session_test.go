package claudesession

import (
	"os"
	"path/filepath"
	"testing"
)

func TestTranscriptTracksActiveBranchAcrossFlushes(t *testing.T) {
	root := t.TempDir()
	t.Setenv("CLAUDE_CONFIG_DIR", root)
	dir := filepath.Join(root, "projects", "fixture")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	const id = "40000000-0000-4000-8000-000000000001"
	f, err := os.Create(filepath.Join(dir, id+".jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	var transcript Transcript
	check := func(records, title, latest string) {
		t.Helper()
		if _, err := f.WriteString(records); err != nil {
			t.Fatal(err)
		}
		got, checkpoint, err := transcript.Refresh(id)
		if err != nil || got != title || checkpoint != latest {
			t.Fatalf("metadata: %q %q %v", got, checkpoint, err)
		}
	}
	check(`{"type":"user","uuid":"a"}
{"type":"assistant","uuid":"b","parentUuid":"a"}
{"type":"ai-title","aiTitle":"First"}
{"type":"assistant","uuid":"ignored","isSidechain":true}
{"type":"progress","uuid":"c","parentUuid":`, "First", "b")
	check(`"a"}
{"type":"custom-title","customTitle":"Second"}
`, "Second", "a")
	check("", "Second", "a")
}
