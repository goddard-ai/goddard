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
		return json.RawMessage(`{"revision":1,"identity":{"id":"10000000-0000-4000-8000-000000000001"},"employees":[{"sessionId":"` + employee + `","personaId":"p","pinnedFiles":["shared/docs","memory/secret"]}],"personas":[{"id":"p"}],"planning":[{"planFile":"plans/frozen.md","finalizedAt":1,"sessionId":"30000000-0000-4000-8000-000000000001"}]}`), nil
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
