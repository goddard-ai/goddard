package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestWorkspaceIssueTemplatesMatchRust(t *testing.T) {
	goClient, rustClient := worktreeOracleClients(t)
	root := t.TempDir()
	dir := filepath.Join(root, ".github", "ISSUE_TEMPLATE")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	id := 3100
	check := func(count int, blank bool) {
		t.Helper()
		id++
		op := map[string]any{"type": "listIssueTemplates", "cwd": root}
		got, want := worktreeRequest(t, goClient, id, op), worktreeRequest(t, rustClient, id, op)
		if got["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatalf("Go %v Rust %v", got, want)
		}
		result := got["payload"].(map[string]any)["result"].(map[string]any)
		if len(result["entries"].([]any)) != count || result["blank_issues_enabled"] != blank {
			t.Fatal(result)
		}
	}
	write := func(path, text string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, path), []byte(text), 0600); err != nil {
			t.Fatal(err)
		}
	}
	check(0, true)
	write("../../ISSUE_TEMPLATE.md", "root fallback")
	write("../ISSUE_TEMPLATE.md", "preferred fallback")
	write("config.yml", "blank_issues_enabled: false\ncontact_links:\n - name: Help\n   url: https://example.invalid\n   about: Support\n - name: no link\n")
	write("Bug.yaml", "name: Report\ndescription: >\n  file a\n  bug\nlabels: [bug, help wanted]\nbody:\n - type: textarea\n")
	check(3, false)
	write("a.md", "---\nname: Request\nabout: Enhancement\ntitle: '[Feature] '\nassignees: one, two\nlabels: [new, feature]\n---\n\n## Describe\n")
	write("invalid.yml", "name: [")
	if err := os.Symlink(filepath.Join(dir, "a.md"), filepath.Join(dir, "ignored.md")); err != nil {
		t.Fatal(err)
	}
	check(4, false)
}
