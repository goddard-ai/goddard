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

func TestBossPersonaReview(t *testing.T) {
	root := t.TempDir()
	seed, err := os.ReadFile("../startup/fresh_boss_roster.json")
	if err != nil {
		t.Fatal(err)
	}
	state, err := continuityObject(seed)
	if err != nil {
		t.Fatal(err)
	}
	run := func(caller, kind string, fields planFields, ok bool) {
		t.Helper()
		action := planFields{"role": json.RawMessage(`"boss"`)}
		action["type"], _ = json.Marshal(kind)
		for k, v := range fields {
			action[k] = v
		}
		body, _ := json.Marshal(action)
		before, _ := json.Marshal(state)
		publish, err := editPersonaDefault(root, state, planFields{"action": body}, caller, 42)
		if err == nil && publish != nil {
			err = publish()
		}
		if (err == nil) != ok {
			t.Fatal(kind, err)
		}
		if !ok {
			after, _ := json.Marshal(state)
			if string(after) != string(before) {
				t.Fatal("rejected action changed state")
			}
		}
	}
	change := planFields{"markdown": json.RawMessage(`"retain the tail"`)}
	run("", "reset", nil, false)
	run("boss", "propose", change, true)
	run("boss", "keep", nil, false)
	run("boss", "adopt", change, false)
	run("", "adopt", planFields{"markdown": change["markdown"], "expectedSaved": json.RawMessage(`"old"`)}, false)
	run("", "adopt", change, true)
	if !strings.Contains(string(state["personas"]), "retain the tail") {
		t.Fatal("missing adopted text")
	}
	run("", "reset", nil, true)
	run("boss", "undo", nil, true)
	run("", "undo", nil, false)
	if !strings.Contains(string(state["personas"]), "retain the tail") {
		t.Fatal("undo lost customization")
	}
	run("boss", "propose", change, true)
	run("", "keep", nil, true)
	if strings.Contains(string(state["personaDefaults"]), "proposal") {
		t.Fatal("proposal still pending")
	}
	run("boss", "propose", change, true)
	run("boss", "dismissProposal", nil, true)
	revisions := []personaRevision{{1, "base"}}
	for kind, metadata := range map[string]planFields{
		"adopt": {"proposal": json.RawMessage(`{"baselineMarkdown":"old"}`)},
		"undo":  {"undo": json.RawMessage(`{"appliedMarkdown":"old","markdown":"previous"}`)},
	} {
		if _, err := reviewPersona(kind, change, metadata, revisions, "newer edit", 42); err == nil {
			t.Fatal(kind, "overwrote edits")
		}
	}
}

func TestBossPersonaComparison(t *testing.T) {
	for _, test := range []struct{ old, new, want string }{
		{"same", "same", ""},
		{"original", "changed", "@@\n-original\n+changed\n"},
		{"a\r\nb\n", "a\nb", ""},
		{"a\nb\nc\nd\ne\nf\ng\nh\ni", "b\nc\nd\ne\nf\ng\nh", "@@\n-a\n b\n c\n d\n@@\n f\n g\n h\n-i\n"},
		{"a\nb\nc\nd\ne", "a\nb\nc\nd\ne\nf", "@@\n c\n d\n e\n+f\n"},
	} {
		if got := personaDiff(test.old, test.new); got != test.want {
			t.Fatalf("comparison %q, want %q", got, test.want)
		}
	}
	raw := json.RawMessage(`{"personaId":"20000000-0000-4000-8000-000000000001","personas":[{"id":"20000000-0000-4000-8000-000000000001","name":"Boss","markdown":"newer"}],"personaDefaults":{"boss":{"startingRevision":1,"undo":{"appliedMarkdown":"newer"},"proposal":{"baselineMarkdown":"older"}}},"personaDefaultNotice":{"updates":[{"role":"boss","adopted":false}]}}`)
	view, err := InspectPersonaDefaults(raw)
	if err != nil {
		t.Fatal(err)
	}
	data, _ := json.Marshal(view)
	for _, want := range []string{`"updatePending":true`, `"undoApplies":true`, `"proposalStale":true`, `"shippedDiff":"@@`, `"customization":"newer"`} {
		if !strings.Contains(string(data), want) {
			t.Fatal(want)
		}
	}
}

func TestBossChooseEmployeeBase(t *testing.T) {
	root := t.TempDir()
	const custom = "20000000-0000-4000-8000-000000000002"
	state, err := continuityObject(json.RawMessage(`{"personaId":"20000000-0000-4000-8000-000000000001","personas":[{"id":"` + custom + `","name":"custom","markdown":"preserve this","permissions":{"computerUse":true}}],"personaDefaults":{"employee":{"seenRevision":1}}}`))
	if err != nil {
		t.Fatal(err)
	}
	op := planFields{"action": json.RawMessage(`{"type":"chooseEmployeeBase","personaId":"` + custom + `"}`)}
	if _, err = editPersonaDefault(root, state, op, "agent", 10); err == nil {
		t.Fatal("agent chose base")
	}
	if _, err = chooseEmployeeBase(root, state, "20000000-0000-4000-8000-000000000001"); err == nil {
		t.Fatal("Boss selected as employee base")
	}
	publish, err := editPersonaDefault(root, state, op, "", 10)
	if err != nil || publish == nil {
		t.Fatal(err)
	}
	if err = publish(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(filepath.Join(root, "boss/files/personas", custom, "PERSONA.md"))
	if err != nil || !strings.HasSuffix(string(data), "\n\npreserve this") || !strings.Contains(string(state["personas"]), `"computerUse":true`) || !strings.Contains(string(state["personaDefaultNotice"]), `"customized":true`) {
		t.Fatal("base choice lost customization or permissions", err)
	}
}
