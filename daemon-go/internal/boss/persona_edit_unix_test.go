//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossDeletePersona(t *testing.T) {
	const id = `"20000000-0000-4000-8000-000000000001"`
	op := planFields{"personaId": json.RawMessage(id)}
	for _, protect := range []string{
		`"personaId":` + id,
		`"employeePersonaId":` + id,
		`"specialistPersonaIds":{"researcher":` + id + `}`,
		`"employees":[{"personaId":` + id + `}]`,
		`"retiredEmployees":[{"personaId":` + id + `}]`,
		`"retiredEmployees":[{}]`,
		`"employees":[]`,
	} {
		state, err := continuityObject(json.RawMessage(`{"personas":[{"id":` + id + `}],` + protect + `}`))
		if err != nil {
			t.Fatal(err)
		}
		before := string(state["personas"])
		err = deletePersona(state, op)
		if protect == `"employees":[]` {
			if err != nil || string(state["personas"]) != "[]" {
				t.Fatal(err)
			}
			if err = deletePersona(state, op); err == nil {
				t.Fatal("missing persona accepted")
			}
		} else if err == nil || string(state["personas"]) != before {
			t.Fatal(protect, err)
		}
	}
}

func TestBossPersonaEdits(t *testing.T) {
	root, ctx := t.TempDir(), t.Context()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	fresh := func() (json.RawMessage, error) {
		return json.RawMessage(`{"revision":1,"identity":{"id":"20000000-0000-4000-8000-000000000001"},"personas":[]}`), nil
	}
	permissions := map[string]any{"computerUse": true}
	input := map[string]any{"id": "00000000-0000-0000-0000-000000000000", "markdown": "original", "name": " Inspector ", "icon": "brain", "defaultPurpose": "helping", "permissions": permissions}
	edit := func(ok bool) planFields {
		t.Helper()
		before, rev, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		body, _ := json.Marshal(input)
		raw, err := gate.EditRoster(ctx, db, "", planFields{"type": json.RawMessage(`"upsertPersona"`), "persona": body}, fresh)
		if (err == nil) != ok {
			t.Fatalf("upsert success=%v: %v", ok, err)
		}
		after, next, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		if !ok {
			if rev != next || string(before) != string(after) {
				t.Fatal("failed edit changed the roster")
			}
			return nil
		}
		var state struct{ Personas []planFields }
		if json.Unmarshal(raw, &state) != nil || len(state.Personas) != 1 {
			t.Fatal("missing persona")
		}
		return state.Personas[0]
	}
	record := edit(true)
	id, err := continuityUUID(record, "id")
	if err != nil || id == input["id"] || string(record["name"]) != `"Inspector"` {
		t.Fatal(id, err)
	}
	edit(false)
	input["id"] = id
	delete(input, "icon")
	delete(input, "defaultPurpose")
	input["markdown"] = "updated"
	record = edit(true)
	if string(record["icon"]) != `"brain"` || string(record["defaultPurpose"]) != `"helping"` {
		t.Fatal("omission cleared defaults")
	}
	input["icon"] = nil
	input["defaultPurpose"] = nil
	record = edit(true)
	if record["icon"] != nil || string(record["defaultPurpose"]) != "null" {
		t.Fatal("failed to clear defaults")
	}
	for _, pin := range []string{"memory/plans/private", "../escape", "memory"} {
		input["pinnedFiles"] = []string{pin}
		edit(false)
	}
	input["pinnedFiles"] = []string{"shared/docs"}
	permissions["bucketIds"] = []string{"fixture"}
	edit(false)
	dir := filepath.Join(root, "boss/files/memory-engine/buckets/fixture")
	if err = os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(dir, "BUCKET.json"), []byte(`{"id":"fixture","name":"Fixture"}`), 0600); err != nil {
		t.Fatal(err)
	}
	edit(true)
	file := filepath.Join(root, "boss/files/personas", id, "PERSONA.md")
	if data, err := os.ReadFile(file); err != nil || string(data) != "updated" {
		t.Fatal(string(data), err)
	}
	if err = os.WriteFile(file, []byte("external"), 0600); err != nil {
		t.Fatal(err)
	}
	input["markdown"] = "overwrite"
	edit(false)
	if data, err := os.ReadFile(file); err != nil || string(data) != "external" {
		t.Fatal("external file changed")
	}
}

func TestBossPersonaCatalog(t *testing.T) {
	var catalog map[string][]personaRevision
	if err := json.Unmarshal(personaCatalog, &catalog); err != nil || len(catalog) != 6 {
		t.Fatal(err)
	}
	seed, err := os.ReadFile("../startup/fresh_boss_roster.json")
	if err != nil {
		t.Fatal(err)
	}
	state, err := continuityObject(seed)
	if err != nil {
		t.Fatal(err)
	}
	records, err := continuityArray(state, "personas")
	if err != nil || len(records) != 6 {
		t.Fatal(err)
	}
	for _, raw := range records {
		p, err := continuityObject(raw)
		if err != nil {
			t.Fatal(err)
		}
		id, err := continuityUUID(p, "id")
		if err != nil {
			t.Fatal(err)
		}
		role, err := personaRole(state, id)
		if err != nil || len(catalog[role]) == 0 {
			t.Fatal(role, err)
		}
		latest, err := continuityRequired[string](p, "markdown")
		if err != nil {
			t.Fatal(err)
		}
		for _, revision := range catalog[role] {
			got, err := refreshPersonaDefault(state, role, revision.Markdown+"\n\nKeep me. ")
			if err != nil || got != latest+"\n\nKeep me. " {
				t.Fatal(role, revision.Revision, err)
			}
		}
	}
	state["personaDefaultNotice"] = json.RawMessage(`{"updates":[{"role":"boss"},{"role":"employee"}]}`)
	if _, err := refreshPersonaDefault(state, "boss", ""); err != nil || strings.Contains(string(state["personaDefaultNotice"]), "boss") {
		t.Fatal(err)
	}
}
