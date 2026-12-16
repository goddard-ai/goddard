package storage

import (
	"encoding/json"
	"testing"
)

func TestTaskMetadataColumnsFenceIdentityAndPreserveUnrelatedData(t *testing.T) {
	oldName := "old auto title"
	landed := uint64(42)
	activity := `{"at":1,"landed":true}`
	original := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "old", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, MetadataRevision: 3, HistoryGeneration: 4, AutoTitle: &oldName, LandedAt: &landed, WorkActivity: &activity}
	projection, err := ProjectSession(original)
	if err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(projection)
	var session map[string]json.RawMessage
	if err = json.Unmarshal(raw, &session); err != nil {
		t.Fatal(err)
	}
	session["title"] = json.RawMessage(`"new"`)
	session["metadata_revision"] = json.RawMessage(`4`)
	result, err := TaskMetadataColumns(original, session)
	if err != nil {
		t.Fatal(err)
	}
	if result.Title != "new" || result.MetadataRevision != 4 || result.AutoTitle == nil || *result.AutoTitle != oldName || result.LandedAt == nil || *result.LandedAt != landed || result.WorkActivity == nil || *result.WorkActivity != activity {
		t.Fatalf("lost unrelated fields: %+v", result)
	}
	*result.AutoTitle = "changed"
	if *original.AutoTitle != "old auto title" {
		t.Fatal("result aliases original")
	}
	for key, value := range map[string]string{"id": `"00000000-0000-4000-8000-000000000003"`, "project_id": `"00000000-0000-4000-8000-000000000003"`, "history_generation": `5`, "metadata_revision": `2`} {
		bad := cloneSession(session)
		bad[key] = json.RawMessage(value)
		if _, err := TaskMetadataColumns(original, bad); err == nil {
			t.Errorf("accepted mismatched %s", key)
		}
	}
}
