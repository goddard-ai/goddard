package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestWorkspaceReferencesMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	root := t.TempDir()
	project, worktree, other := filepath.Join(root, "project"), filepath.Join(root, "employee"), filepath.Join(root, "other")
	for _, dir := range []string{project, worktree, other} {
		if err := os.MkdirAll(filepath.Join(dir, "src"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "src", "shared.rs"), []byte("fixture"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	worktreeTestGit(t, other, "init", "--quiet")
	if err := os.Symlink(filepath.Join(other, "src"), filepath.Join(root, "link")); err != nil {
		t.Fatal(err)
	}
	outside := filepath.Join(root, "outside.rs")
	if err := os.WriteFile(outside, []byte("outside"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(project, "src", "only-project.rs"), []byte("project"), 0600); err != nil {
		t.Fatal(err)
	}
	missing := filepath.Join(root, "removed")
	fileWorktree := filepath.Join(root, "not-directory")
	if err := os.WriteFile(fileWorktree, nil, 0600); err != nil {
		t.Fatal(err)
	}
	tests := []struct {
		name    string
		context map[string]any
		path    *string
	}{}
	ctx := func(w any) map[string]any { return map[string]any{"projectRoot": project, "worktree": w} }
	add := func(name string, context map[string]any, path string) {
		tests = append(tests, struct {
			name    string
			context map[string]any
			path    *string
		}{name, context, &path})
	}
	tests = append(tests, struct {
		name    string
		context map[string]any
		path    *string
	}{"workspace", ctx(worktree), nil}, struct {
		name    string
		context map[string]any
		path    *string
	}{"missing-worktree", ctx(missing), nil}, struct {
		name    string
		context map[string]any
		path    *string
	}{"file-worktree", ctx(fileWorktree), nil}, struct {
		name    string
		context map[string]any
		path    *string
	}{"no-worktree", map[string]any{"projectRoot": project}, nil})
	add("relative", ctx(worktree), "src/shared.rs")
	add("relative-dot", ctx(worktree), "src/./shared.rs")
	add("relative-parent", ctx(worktree), "src/../src/shared.rs")
	add("relative-empty", ctx(worktree), "")
	add("primary-copy", ctx(worktree), filepath.Join(project, "src", "shared.rs"))
	add("primary-only", ctx(worktree), filepath.Join(project, "src", "only-project.rs"))
	add("other-checkout", ctx(worktree), filepath.Join(other, "src", "shared.rs"))
	add("symlink-parent-other-checkout", ctx(worktree), root+"/link/../src/shared.rs")
	add("outside", ctx(worktree), outside)
	add("missing-in-worktree", ctx(worktree), filepath.Join(project, "src", "not-yet.rs"))
	add("removed-worktree", ctx(missing), filepath.Join(missing, "src", "shared.rs"))
	add("same-root", ctx(worktree), project)
	add("absolute-parent", ctx(worktree), project+"/src/../src/shared.rs")
	add("absolute-dot", ctx(worktree), project+"/src/./shared.rs")
	add("absolute-repeated-separators", ctx(worktree), project+"//src//shared.rs")
	add("absolute-prefix-sibling", ctx(worktree), project+"-sibling/src/shared.rs")
	add("trailing-slash-base", ctx(worktree+"/"), "src/shared.rs")
	add("relative-dot-prefix", ctx(worktree), "./src/shared.rs")
	add("relative-empty-base", map[string]any{"projectRoot": ""}, "file.rs")
	add("absolute-empty-project", map[string]any{"projectRoot": "", "worktree": worktree}, filepath.Join(other, "src", "shared.rs"))
	for i, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			op := map[string]any{"type": "resolveReferenceWorkspace", "context": tc.context}
			if tc.path != nil {
				op["type"] = "resolveReferenceFile"
				op["path"] = *tc.path
			}
			expected := worktreeRequest(t, rustClient, 1000+i, op)
			actual := worktreeRequest(t, goClient, 1000+i, op)
			if !reflect.DeepEqual(actual, expected) {
				t.Fatalf("Rust: %+v\nGo: %+v", expected, actual)
			}
		})
	}
}

func TestWorkspaceReferencesRejectInvalidContextAndAgent(t *testing.T) {
	b := &WorkspaceFileBackend{}
	for _, command := range []string{
		`{"type":"workspace","operation":{"type":"resolveReferenceWorkspace"}}`,
		`{"type":"workspace","operation":{"type":"resolveReferenceWorkspace","context":{"projectRoot":null}}}`,
		`{"type":"workspace","operation":{"type":"resolveReferenceWorkspace","context":{"projectRoot":"/x","worktree":42}}}`,
		`{"type":"workspace","operation":{"type":"resolveReferenceWorkspace","context":{"projectRoot":"/x","projectRoot":"/y"}}}`,
		`{"type":"workspace","operation":{"type":"resolveReferenceFile","context":{"projectRoot":"/x"},"path":null}}`,
	} {
		if _, err := b.Handle(context.Background(), transport.Request{Command: json.RawMessage(command)}, ""); err == nil {
			t.Fatalf("accepted invalid command %s", command)
		}
	}
	for _, kind := range []string{"resolveReferenceWorkspace", "resolveReferenceFile"} {
		command, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": kind, "context": map[string]any{"projectRoot": t.TempDir()}, "path": "file"}})
		if _, err := b.Handle(context.Background(), transport.Request{Command: command}, fixtureID); err == nil {
			t.Fatalf("agent credential reached %s", kind)
		}
	}
}
