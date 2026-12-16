package storage

import "testing"

func TestWorkspaceDecodeBackfillsAndRejectsMalformed(t *testing.T) {
	workspace, ok := decodeWorkspace([]byte(`{"kind":"worktree","path":"/work/tree/","adoptedBy":"00000000000040008000000000000001","borrowed":true}`))
	if !ok || workspace["name"] != "tree" || workspace["adoptedBy"] != "00000000-0000-4000-8000-000000000001" || workspace["borrowed"] != true {
		t.Fatalf("workspace %+v %v", workspace, ok)
	}
	for _, raw := range []string{`{"kind":"worktree","path":"a","path":"b"}`, `{"kind":"worktree","path":"a","name":null}`, `{"kind":"worktree","path":"a","borrowed":null}`, `{"kind":"worktree","Path":"a"}`} {
		if _, ok := decodeWorkspace([]byte(raw)); ok {
			t.Errorf("accepted %s", raw)
		}
	}
}
