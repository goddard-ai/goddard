package storage

import (
	"encoding/json"
	"testing"
)

func TestLiveCatalogPreservesOrderAndDetachesState(t *testing.T) {
	s := NewLiveSessions(nil)
	branch := "main"
	bookmark := []int{1, 2}
	projects := []Project{{ID: "project", QABranch: &branch, Bookmark: &bookmark}}
	s.ReplaceProjects(projects)
	branch = "changed"
	bookmark[0] = 9
	first := liveFixture("first", false)
	second := liveFixture("second", true)
	second["id"] = json.RawMessage(`"00000000-0000-4000-8000-000000000002"`)
	second["messages"] = json.RawMessage(`[{"content":"large transcript"}]`)
	if err := s.Put(first); err != nil {
		t.Fatal(err)
	}
	if err := s.Put(second); err != nil {
		t.Fatal(err)
	}
	updated := liveFixture("updated", false)
	if err := s.Put(updated); err != nil {
		t.Fatal(err)
	}
	gotProjects, entries := s.CatalogSnapshot()
	if len(entries) != 2 || string(entries[0].Projection["title"]) != `"updated"` || string(entries[1].Projection["title"]) != `"second"` || !entries[0].Started || !entries[1].Started || string(entries[1].Projection["messages"]) != `[]` || *gotProjects[0].QABranch != "main" || (*gotProjects[0].Bookmark)[0] != 1 {
		t.Fatalf("projects=%+v entries=%+v", gotProjects, entries)
	}
	*gotProjects[0].QABranch = "mutated"
	(*gotProjects[0].Bookmark)[0] = 8
	entries[0].Projection["title"][1] = 'x'
	again, snapshot := s.CatalogSnapshot()
	if *again[0].QABranch != "main" || (*again[0].Bookmark)[0] != 1 || string(snapshot[0].Projection["title"]) != `"updated"` {
		t.Fatal("snapshot aliases live state")
	}
	if err := s.Remove(liveTestID); err != nil {
		t.Fatal(err)
	}
	if err := s.Put(first); err != nil {
		t.Fatal(err)
	}
	_, entries = s.CatalogSnapshot()
	if string(entries[0].Projection["title"]) != `"second"` || string(entries[1].Projection["title"]) != `"first"` {
		t.Fatalf("reinsert order %+v", entries)
	}
}
