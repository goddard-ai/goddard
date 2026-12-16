package storage

import (
	"encoding/json"
	"testing"
)

func TestNewSessionSaveAdmission(t *testing.T) {
	session := sessionSaveFields(`{"id":"00000000-0000-4000-8000-000000000001","project_id":"00000000-0000-4000-8000-000000000002","title":"draft","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[],"turns":[],"transcript_blocks":[]}`)
	if got, err := prepareNewSessionSave(session); err != nil || got != nil {
		t.Fatalf("draft admitted: %+v %v", got, err)
	}
	skeleton := cloneSession(session)
	skeleton["detail_loaded"] = json.RawMessage(`false`)
	if got, err := prepareNewSessionSave(skeleton); err != nil || got != nil {
		t.Fatalf("skeleton admitted: %+v %v", got, err)
	}
	started := cloneSession(session)
	started["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"hello","created_at":1,"streaming":false}]`)
	prepared, err := prepareNewSessionSave(started)
	if err != nil || prepared == nil || prepared.write == nil {
		t.Fatalf("started task rejected: %+v %v", prepared, err)
	}
	incognito := cloneSession(started)
	incognito["incognito"] = json.RawMessage(`true`)
	private, err := prepareNewSessionSave(incognito)
	if err != nil || private == nil || private.write != nil {
		t.Fatalf("incognito persisted: %+v %v", private, err)
	}
	overflow := cloneSession(started)
	overflow["metadata_revision"] = json.RawMessage(`9223372036854775807`)
	if _, err := prepareNewSessionSave(overflow); err == nil {
		t.Fatal("exhausted new-session revision accepted")
	}
}
