//go:build darwin || linux

package boss

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossFiles(t *testing.T) {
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
	const employee = "20000000-0000-4000-8000-000000000001"
	fresh := func() (json.RawMessage, error) {
		return json.RawMessage(`{"revision":1,"identity":{"id":"10000000-0000-4000-8000-000000000001"},"employees":[{"sessionId":"` + employee + `","personaId":"p","pinnedFiles":["shared/docs","memory/secret"]}],"personas":[{"id":"p","markdown":"assigned role"},{"id":"other","markdown":"private role"}],"planning":[{"planFile":"plans/frozen.md","finalizedAt":1,"sessionId":"30000000-0000-4000-8000-000000000001"}]}`), nil
	}
	run := func(caller, kind, name, body string, success bool) string {
		t.Helper()
		out, err := gate.FileOperation(ctx, db, caller, kind, name, body, fresh)
		if (err == nil) != success {
			t.Fatalf("%s %s success=%v: %v", kind, name, success, err)
		}
		raw, _ := json.Marshal(out)
		return string(raw)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	blocked, cancel := context.WithCancel(ctx)
	cancel()
	if _, err := gate.FileOperation(blocked, db, "", "writeFile", "plans/test.md", "cancelled", fresh); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled write: %v", err)
	}
	timer := time.AfterFunc(30*time.Millisecond, lease.Close)
	defer timer.Stop()
	if out := run("", "listFiles", "personas", "", true); !strings.Contains(out, "personas/p") {
		t.Fatal(out)
	}
	if out := run(employee, "readFile", "personas/p/PERSONA.md", "", true); !strings.Contains(out, "assigned role") {
		t.Fatal(out)
	}
	run(employee, "readFile", "personas/other/PERSONA.md", "", false)
	if err := os.WriteFile(filepath.Join(root, "boss/files/personas/p/PERSONA.md"), []byte("existing"), 0600); err != nil {
		t.Fatal(err)
	}
	if out := run(employee, "readFile", "personas/p/PERSONA.md", "", true); !strings.Contains(out, "existing") {
		t.Fatal(out)
	}
	run("", "createFolder", "shared/docs", "", true)
	run("", "writeFile", "shared/docs/note", "visible", true)
	run("", "writeFile", "shared/private", "hidden", true)
	run("", "writeFile", "memory/secret", "hidden", true)
	run("", "writeFile", "memory/plans//draft", "plan", true)
	run(employee, "readFile", "shared/docs/note", "", true)
	run(employee, "readFile", "memory/secret", "", false)
	run(employee, "readFile", "shared/private", "", false)
	run(employee, "writeFile", "shared/docs/note", "bad", false)
	if got := run(employee, "listFiles", "shared", "", true); !strings.Contains(got, "shared/docs") || strings.Contains(got, "private") {
		t.Fatal(got)
	}
	if got := run(employee, "readFile", "plans/draft", "", true); !strings.Contains(got, `"content":"plan"`) {
		t.Fatal(got)
	}
	files := filepath.Join(root, "boss", "files")
	for _, link := range []string{"alias", "shared/docs/link"} {
		if err := os.Symlink(filepath.Join(files, "memory"), filepath.Join(files, link)); err != nil {
			t.Fatal(err)
		}
	}
	before, rev, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"../bad", "/bad", "a/../b", "plans//frozen.md", "memory/plans/./frozen.md", "personas/p/PERSONA.md", "alias/secret", "shared/docs/link", "shared/docs/link/secret"} {
		run("", "writeFile", name, "rejected", false)
	}
	run("", "writeFile", "large", strings.Repeat("a", maxBossFileBytes+1), false)
	run(employee, "readFile", "shared/docs/link/secret", "", false)
	if got := run("", "listFiles", "shared/docs", "", true); strings.Contains(got, "link") {
		t.Fatal(got)
	}
	if got := run("", "readFile", "memory/secret", "", true); !strings.Contains(got, "hidden") {
		t.Fatal(got)
	}
	after, next, err := ReadSnapshot(ctx, db)
	if err != nil || next != rev || string(before) != string(after) || !strings.Contains(string(after), `"revision":6`) {
		t.Fatalf("revision %d -> %d: %v", rev, next, err)
	}
}

func TestBossFilePreview(t *testing.T) {
	const plan = "40000000-0000-4000-8000-000000000001"
	const session = "50000000-0000-4000-8000-000000000001"
	const owner = "60000000-0000-4000-8000-000000000001"
	const approved = "2687f86ed6784b8a5fca36e6c468e12aa44dc3c7e8137e3160d1a95079bdcd02"
	const draft = "4294aa88a857d65f5ffbf6396094e5df9442499c3fab183e87abdbd9937e3ac3"
	root := t.TempDir()
	grant := fileGrant{}
	state := map[string]json.RawMessage{"identity": json.RawMessage(`{"id":"` + owner + `"}`)}
	record := map[string]any{"id": plan, "sessionId": session, "planFile": "plans/demo.md"}
	check := func(ref, content, digest string) {
		t.Helper()
		var err error
		state["planning"], err = json.Marshal([]any{record})
		if err != nil {
			t.Fatal(err)
		}
		result, err := grant.previewPlan(root, state, ref)
		if digest == "" {
			if err == nil {
				t.Fatal("accepted invalid preview", ref)
			}
			return
		}
		if err != nil {
			t.Fatal(err)
		}
		data := result.(map[string]any)
		review := data["reviewed"].(map[string]string)
		if data["type"] != "planPreview" || data["content"] != content || review["contentDigest"] != digest || review["ownerId"] != owner || review["planId"] != plan {
			t.Fatal(data)
		}
	}
	check("demo.md", "", "")
	if _, err := (fileGrant{owner: true}).operate(root, "writeFile", "plans/demo.md", "draft\r\n"); err != nil {
		t.Fatal(err)
	}
	for _, ref := range []string{session, plan, "demo.md", " workspace/plans/demo.md ", "memory/plans/demo.md", "plans/demo.md"} {
		check(ref, "draft\r\n", draft)
	}
	check("../demo.md", "", "")
	latest := map[string]any{"id": "70000000-0000-4000-8000-000000000001", "content": "approved", "actor": "user", "review": map[string]string{"ownerId": owner, "planId": plan, "contentDigest": approved}}
	record["approvedRevisions"] = []any{latest}
	check(plan, "", "")
	record["finalizedAt"] = 1
	check(plan, "approved", approved)
	latest["actor"] = "boss"
	check(plan, "", "")
	latest["actor"] = "user"
	latest["content"] = "altered"
	check(plan, "", "")
}

func TestMigratePlanDocuments(t *testing.T) {
	root := t.TempDir()
	files := filepath.Join(root, "boss/files")
	legacy := filepath.Join(files, "memory/plans")
	plans := filepath.Join(files, "plans")
	put := func(dir, name, body string) {
		t.Helper()
		path := filepath.Join(dir, name)
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(body), 0600); err != nil {
			t.Fatal(err)
		}
	}
	check := func(dir, name, want string) {
		t.Helper()
		raw, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil || string(raw) != want {
			t.Fatal(name, string(raw), err)
		}
	}
	put(legacy, "deep/a.md", "current")
	MigratePlanDocuments(root)
	check(plans, "deep/a.md", "current")
	if _, err := os.Lstat(legacy); !os.IsNotExist(err) {
		t.Fatal(err)
	}
	put(legacy, "deep/a.md", "older")
	put(legacy, "deep/b.md", "missing")
	put(legacy, "escape/c.md", "private")
	outside := t.TempDir()
	if err := os.Symlink(outside, filepath.Join(plans, "escape")); err != nil {
		t.Fatal(err)
	}
	MigratePlanDocuments(root)
	MigratePlanDocuments(root)
	check(plans, "deep/a.md", "current")
	check(legacy, "deep/a.md", "older")
	check(plans, "deep/b.md", "missing")
	check(legacy, "escape/c.md", "private")
	if _, err := os.Lstat(filepath.Join(outside, "c.md")); !os.IsNotExist(err) {
		t.Fatal(err)
	}
}
