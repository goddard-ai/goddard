package storage

import "testing"

func TestProjectSessionHandlesWorkspaceAndUnsupportedMetadata(t *testing.T) {
	workspace := `{"kind":"worktree","path":"/tmp/branch","borrowed":true}`
	row := SessionColumns{ID: "id", ProjectID: "project", Provider: "openCode2", Status: "idle", Workspace: &workspace}
	got, err := ProjectSession(row)
	if err != nil {
		t.Fatal(err)
	}
	if got["provider"] != "openCode" || got["detail_loaded"] != false {
		t.Fatalf("projection %+v", got)
	}
	w, ok := got["workspace"].(map[string]any)
	if !ok || w["name"] != "branch" || w["borrowed"] != true {
		t.Fatalf("workspace %+v", got["workspace"])
	}
	metadata := `{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"auto"}},"auto_route":true,"route_decision":{"reason":"x"}}`
	row.Planning = &metadata
	if projected, err := ProjectSession(row); err != nil || projected["planning"] != nil {
		t.Fatalf("invalid planning must be ignored: %+v %v", projected, err)
	}
	row.Planning = nil
	row.Provider = "unknown"
	if _, err = ProjectSession(row); err == nil {
		t.Fatal("unknown provider was accepted")
	}
}
