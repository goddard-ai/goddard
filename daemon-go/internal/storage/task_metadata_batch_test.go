package storage

import (
	"encoding/json"
	"math"
	"reflect"
	"slices"
	"strings"
	"testing"
)

func TestTaskMetadataBatchValidationAndCascade(t *testing.T) {
	id := "00000000-0000-4000-8000-000000000001"
	child := "00000000-0000-4000-8000-000000000002"
	grandchild := "00000000-0000-4000-8000-000000000003"
	project := "00000000-0000-4000-8000-000000000004"
	makeSession := func(id string) map[string]json.RawMessage {
		return map[string]json.RawMessage{"id": json.RawMessage(`"` + id + `"`), "project_id": json.RawMessage(`"` + project + `"`), "title": json.RawMessage(`"old"`), "status": json.RawMessage(`"idle"`), "metadata_revision": json.RawMessage(`2`), "updated_at": json.RawMessage(`50`)}
	}
	root, a, b := makeSession(id), makeSession(child), makeSession(grandchild)
	a["side_chat_of"] = json.RawMessage(`"` + id + `"`)
	b["side_chat_of"] = json.RawMessage(`"` + child + `"`)
	ctx := TaskMetadataContext{Sessions: []map[string]json.RawMessage{root, a, b}, ProjectPaths: map[string]string{project: "/repo"}, Now: func() uint64 { return 100 }}
	edit := func(raw string) TaskMetadataEdit {
		e, err := DecodeTaskMetadataEdit(json.RawMessage(raw))
		if err != nil {
			t.Fatal(err)
		}
		return e
	}
	updates := []TaskMetadataUpdate{{id, edit(`{"type":"rename","title":"  new  "}`)}, {id, edit(`{"type":"placement","dormant_at":1}`)}, {id, edit(`{"type":"archive","archived_at":10}`)}}
	result, err := PlanTaskMetadataBatch(ctx, updates)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(result.SavedIDs, []string{id, id, id}) || !reflect.DeepEqual(result.NewlyArchived, []string{id}) || !reflect.DeepEqual(result.CascadedIDs, []string{child, grandchild}) {
		t.Fatalf("effects: %+v", result)
	}
	if len(result.Sessions) != 1 || string(result.Sessions[0]["title"]) != `"new"` || string(result.Sessions[0]["metadata_revision"]) != "5" || string(result.Sessions[0]["updated_at"]) != "100" || string(result.Sessions[0]["dormant_at"]) != "100" {
		t.Fatalf("result: %+v", result.Sessions)
	}
	if string(root["title"]) != `"old"` || string(root["metadata_revision"]) != "2" {
		t.Fatal("planner mutated source")
	}
	move := edit(`{"type":"workspace","workspace":{"kind":"worktree","path":"/new"},"moved_from":"/repo/."}`)
	if _, err := PlanTaskMetadataBatch(ctx, []TaskMetadataUpdate{{id, move}}); err != nil {
		t.Fatalf("equivalent workspace path rejected: %v", err)
	}
	if slices.Equal(metadataPathComponents("/repo/../other"), metadataPathComponents("/other")) {
		t.Fatal("path comparison resolved a parent component")
	}
	for _, tc := range []struct {
		name    string
		context TaskMetadataContext
		edits   []TaskMetadataUpdate
		message string
	}{
		{"unknown target", ctx, []TaskMetadataUpdate{{child, edit(`{"type":"rename","title":"ok"}`)}, {"00000000-0000-4000-8000-000000000099", edit(`{"type":"rename","title":"x"}`)}}, "task no longer exists"},
		{"empty title", ctx, []TaskMetadataUpdate{{id, edit(`{"type":"rename","title":"  "}`)}}, "task title must not be empty"},
		{"agent configuration", func() TaskMetadataContext { c := ctx; c.Agent = true; return c }(), []TaskMetadataUpdate{{id, edit(`{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"auto"}},"auto_route":false}`)}}, "configuration edits require user authority"},
		{"exhausted revision", func() TaskMetadataContext {
			c := ctx
			s := cloneSession(root)
			s["metadata_revision"], _ = json.Marshal(uint64(math.MaxInt64))
			c.Sessions = []map[string]json.RawMessage{s}
			return c
		}(), []TaskMetadataUpdate{{id, edit(`{"type":"rename","title":"x"}`)}}, "task metadata revision exhausted"},
		{"stale workspace", ctx, []TaskMetadataUpdate{{id, edit(`{"type":"workspace","workspace":{"kind":"worktree","path":"/new"},"moved_from":"/else"}`)}}, "task checkout changed before the move"},
		{"busy workspace", func() TaskMetadataContext {
			c := ctx
			s := cloneSession(root)
			s["status"] = json.RawMessage(`"working"`)
			c.Sessions = []map[string]json.RawMessage{s}
			return c
		}(), []TaskMetadataUpdate{{id, edit(`{"type":"workspace","workspace":{"kind":"worktree","path":"/new"},"moved_from":"/repo"}`)}}, "task cannot move to a worktree while busy or managed"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := PlanTaskMetadataBatch(tc.context, tc.edits); err == nil || !strings.Contains(err.Error(), tc.message) {
				t.Fatalf("got %v", err)
			}
		})
	}
}
