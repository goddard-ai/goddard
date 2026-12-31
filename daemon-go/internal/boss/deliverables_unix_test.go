//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestDeliverableLifecycle(t *testing.T) {
	ctx := t.Context()
	gate, db, _, employee, _ := reportRoster(t)
	root := t.TempDir()
	path := filepath.Join(root, "report.md")
	write := func(content string) {
		t.Helper()
		if err := os.WriteFile(path, []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write("draft")
	grant, err := EmployeeAgentAuthority(ctx, db, employee)
	if err != nil || grant == nil {
		t.Fatal(err)
	}
	workspace := func() (string, error) { return root, nil }
	name := "  Report  "
	publish := DeliverableOperation{Kind: "publishDeliverable", Path: path, Name: &name}
	result, err := gate.Deliverable(grant(ctx), db, employee, publish, workspace, nil)
	if err != nil {
		t.Fatal(err)
	}
	response := result.(map[string]any)
	row := response["deliverable"].(deliverableRecord)
	if row.Name != "Report" || row.Path == path || row.SourcePath == nil || *row.SourcePath != path || response["reference"] != "deliverable:"+row.ID || row.Directory {
		t.Fatal(row)
	}
	check := func(expected string) {
		t.Helper()
		data, err := os.ReadFile(row.Path)
		if err != nil || string(data) != expected {
			t.Fatal("snapshot", string(data), err)
		}
	}
	check("draft")
	if _, err := gate.Deliverable(grant(ctx), db, employee, DeliverableOperation{Kind: "dismissDeliverable", ID: row.ID}, workspace, nil); err == nil {
		t.Fatal("employee dismissed deliverable")
	}
	for _, kind := range []string{"pinDeliverable", "archiveDeliverable", "sweepDeliverable", "markDeliverableViewed"} {
		if _, err = gate.Deliverable(ctx, db, "", DeliverableOperation{Kind: kind, ID: row.ID, Value: true}, nil, nil); err != nil {
			t.Fatal(err)
		}
	}
	write("replacement")
	name = "Updated report"
	if _, err = db.Exec(`CREATE TRIGGER refuse_deliverable BEFORE INSERT ON boss_records WHEN NEW.collection='deliverables' BEGIN SELECT RAISE(ABORT,'blocked');END`); err != nil {
		t.Fatal(err)
	}
	if _, err = gate.Deliverable(ctx, db, "", publish, nil, nil); err == nil || !strings.Contains(err.Error(), "blocked") {
		t.Fatal("expected rollback", err)
	}
	if _, err = db.Exec("DROP TRIGGER refuse_deliverable"); err != nil {
		t.Fatal(err)
	}
	check("draft")
	if _, err = gate.Deliverable(ctx, db, "", publish, nil, nil); err != nil {
		t.Fatal(err)
	}
	check("replacement")
	raw, _, err := ReadSnapshot(ctx, db)
	var state struct{ Deliverables []deliverableRecord }
	if err != nil || json.Unmarshal(raw, &state) != nil || len(state.Deliverables) != 1 {
		t.Fatal("record missing", err)
	}
	updated := state.Deliverables[0]
	if updated.ID != row.ID || updated.PinnedAt == nil || updated.ArchivedAt == nil || updated.DormantAt == nil || updated.ViewedAt == nil || updated.CreatedAt != row.CreatedAt {
		t.Fatal("republish reset metadata", updated)
	}
	if err = os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err = RecoverDeliverables(gate.owner.Root(), raw); err != nil {
		t.Fatal(err)
	}
	check("replacement")
	write("live")
	publish.Reference = true
	result, err = gate.Deliverable(ctx, db, "", publish, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	ref := result.(map[string]any)["deliverable"].(deliverableRecord)
	if ref.ID != row.ID || ref.Path != path || ref.SourcePath != nil {
		t.Fatal(ref)
	}
	if _, err = os.Stat(row.Path); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("snapshot survived reference", err)
	}
	if _, err = gate.Deliverable(ctx, db, "", DeliverableOperation{Kind: "dismissDeliverable", ID: row.ID}, nil, nil); err != nil {
		t.Fatal(err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != "live" {
		t.Fatal("source changed", err)
	}
}

func TestDeliverableCopyBoundaries(t *testing.T) {
	ctx := t.Context()
	gate, db, _, employee, _ := reportRoster(t)
	dir, outside := t.TempDir(), t.TempDir()
	grant, err := EmployeeAgentAuthority(ctx, db, employee)
	if err != nil || grant == nil {
		t.Fatal(err)
	}
	publish := func(source string, reference bool) (any, error) {
		return gate.Deliverable(grant(ctx), db, employee, DeliverableOperation{Kind: "publishDeliverable", Path: source, Reference: reference}, func() (string, error) { return dir, nil }, nil)
	}
	link := filepath.Join(dir, "escape")
	if err = os.Symlink(outside, link); err != nil {
		t.Fatal(err)
	}
	for _, p := range []string{link, outside} {
		if _, err = publish(p, true); err == nil || !strings.Contains(err.Error(), "own workspace") {
			t.Fatal("outside reference", p, err)
		}
	}
	if _, err = publish(dir, false); err == nil || !strings.Contains(err.Error(), "symlinks") {
		t.Fatal("nested link", err)
	}
	if err = os.Remove(link); err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(dir, "large")
	if err = os.WriteFile(file, nil, 0600); err != nil {
		t.Fatal(err)
	}
	if err = os.Truncate(file, maxDeliverableBytes+1); err != nil {
		t.Fatal(err)
	}
	if _, err = publish(dir, false); err == nil || !strings.Contains(err.Error(), "256 MiB") {
		t.Fatal("size limit", err)
	}
	if err = os.Truncate(file, 2); err != nil {
		t.Fatal(err)
	}
	result, err := publish(dir, false)
	if err != nil {
		t.Fatal(err)
	}
	row := result.(map[string]any)["deliverable"].(deliverableRecord)
	if _, err = os.Stat(filepath.Join(row.Path, "large")); err != nil || !row.Directory {
		t.Fatal("directory copy", err)
	}
}

func TestDeliverableSnapshotRecovery(t *testing.T) {
	const id = "10000000-0000-4000-8000-000000000001"
	for _, scenario := range []struct {
		name string
		dirs []string
		want string
	}{
		{"first publish", []string{".stage-"}, ".stage-"},
		{"replacement before intent", []string{"", ".stage-"}, ""},
		{"published before swap", []string{"", ".publish-"}, ".publish-"},
		{"interrupted swap", []string{".backup-", ".publish-"}, ".publish-"},
		{"restore backup", []string{".backup-"}, ".backup-"},
		{"finished swap", []string{"", ".backup-"}, ""},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			root := t.TempDir()
			store := filepath.Join(root, "boss", "deliverables")
			for _, prefix := range scenario.dirs {
				dir := filepath.Join(store, prefix+id)
				if err := os.MkdirAll(dir, 0700); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(filepath.Join(dir, "file"), []byte(prefix+"bytes"), 0600); err != nil {
					t.Fatal(err)
				}
			}
			raw := json.RawMessage(`{"deliverables":[{"id":"` + id + `","sourcePath":"/old"}]}`)
			for i := 0; i < 2; i++ {
				if err := RecoverDeliverables(root, raw); err != nil {
					t.Fatal(err)
				}
			}
			entries, err := os.ReadDir(store)
			if err != nil || len(entries) != 1 || entries[0].Name() != id {
				t.Fatal("unexpected store", entries, err)
			}
			data, err := os.ReadFile(filepath.Join(store, id, "file"))
			if err != nil || string(data) != scenario.want+"bytes" {
				t.Fatal("wrong snapshot", string(data), err)
			}
		})
	}
}

func TestDeliverablePlanOwnership(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "boss", "files", "plans")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"registered.md", "draft.md"} {
		source := filepath.Join(dir, name)
		if err := os.WriteFile(source, nil, 0600); err != nil {
			t.Fatal(err)
		}
		source, err := filepath.EvalSymlinks(source)
		if err != nil {
			t.Fatal(err)
		}
		plan := deliverablePlan(root, json.RawMessage(`[{"id":"owner","planFile":"plans/registered.md"}]`), source)
		if (plan == "owner") != (name == "registered.md") {
			t.Fatal("incorrect plan owner", plan, name)
		}
	}
}
