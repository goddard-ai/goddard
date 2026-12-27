package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestWorkspaceArchiveMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	root := t.TempDir()
	repo := setupWorktreeRepo(t, root)
	id := 2600
	compare := func(cwd string) {
		t.Helper()
		for _, quick := range []bool{true, false} {
			id++
			op := map[string]any{"type": "inspectArchivePreview", "cwd": cwd, "base": "main", "eligibility_only": quick}
			got, want := worktreeRequest(t, goClient, id, op), worktreeRequest(t, rustClient, id, op)
			if got["status"] != "ok" || !reflect.DeepEqual(got, want) {
				t.Fatalf("quick=%t Go %v Rust %v", quick, got, want)
			}
		}
	}
	compare(filepath.Join(root, "missing"))
	compare(root)
	compare(repo)
	worktreeTestGit(t, repo, "remote", "add", "origin", filepath.Join(root, "local.git"))
	worktreeTestGit(t, repo, "commit", "--allow-empty", "-m", "additional")
	compare(repo)
	if err := os.Remove(filepath.Join(repo, "packages/app/file.txt")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "untouched"), []byte("local"), 0600); err != nil {
		t.Fatal(err)
	}
	compare(repo)
}

func TestWorkspaceReclaimMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	var results []string
	for i, client := range []*websocket.Conn{goClient, rustClient} {
		root := canonicalBranchPath(t.TempDir())
		repo := setupWorktreeRepo(t, root)
		file := func(name, text string) string {
			t.Helper()
			path := filepath.Join(repo, name)
			if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, []byte(text), 0600); err != nil {
				t.Fatal(err)
			}
			return path
		}
		file(".gitignore", "target/\nnode_modules/\ndist/\nprivate/\nbuild/\n")
		keep := file("build/tracked", "source")
		worktreeTestGit(t, repo, "add", "-f", "build/tracked")
		secret := file("private/local", "keep")
		stale := file("dist/late", "now tracked")
		file("target/deep/output", "test")
		file("packages/app/node_modules/dep/data", "fixture")
		if err := os.Symlink("../../private", filepath.Join(repo, "target/deep/link")); err != nil {
			t.Fatal(err)
		}
		call := func(index int, op map[string]any) {
			t.Helper()
			op["cwd"] = repo
			got := worktreeRequest(t, client, 2700+index, op)
			if got["status"] != "ok" {
				t.Fatal(got)
			}
			data, err := json.Marshal(got)
			if err != nil {
				t.Fatal(err)
			}
			value := strings.ReplaceAll(string(data), root, "ROOT")
			if i == 0 {
				results = append(results, value)
			} else if results[index] != value {
				t.Fatal("Go", results[index], "Rust", value)
			}
		}
		call(0, map[string]any{"type": "inspectReclaimable"})
		worktreeTestGit(t, repo, "add", "-f", "dist/late")
		paths := []string{filepath.Dir(keep), filepath.Dir(secret), filepath.Dir(stale), filepath.Join(repo, "target"), filepath.Join(repo, "packages/app/node_modules"), repo, root}
		call(1, map[string]any{"type": "reclaimPaths", "paths": paths})
		for _, path := range []string{keep, secret, stale} {
			if _, err := os.Stat(path); err != nil {
				t.Fatal(err)
			}
		}
		for _, path := range paths[3:5] {
			if _, err := os.Stat(path); !os.IsNotExist(err) {
				t.Fatal("failed to reclaim", path)
			}
		}
	}
}

func TestWorkspaceReclaimRefusesSymlinkTraversal(t *testing.T) {
	root := t.TempDir()
	outside := t.TempDir()
	target := filepath.Join(outside, "target")
	if err := os.Mkdir(target, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(outside, filepath.Join(root, "link")); err != nil {
		t.Fatal(err)
	}
	dir, err := os.OpenRoot(root)
	if err != nil {
		t.Fatal(err)
	}
	defer dir.Close()
	if _, err := reclaimDirectory(t.Context(), dir, "link/target", true); err == nil {
		t.Fatal("followed symlink")
	}
	if _, err := os.Stat(target); err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "reclaimPaths", "cwd": root, "paths": []string{target}}})
	if _, err := (&WorkspaceFileBackend{}).Handle(t.Context(), transport.Request{Command: raw}, "agent"); err == nil {
		t.Fatal("agent could reclaim files")
	}
}
