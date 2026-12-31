package backend

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestProjectlessWorkspaceCrossRestore(t *testing.T) {
	home := t.TempDir()
	root := filepath.Join(home, ".goddard", "projects")
	g, r := worktreeOracleClientsIn(t, &WorkspaceFileBackend{SubmissionProjectless: storage.NewProjectlessStore(root)}, home)
	for i := 0; i < 2; i++ {
		writer, reader := g, r
		if i == 1 {
			writer, reader = r, g
		}
		id := 960 + i*4
		result := worktreeRequest(t, writer, id, map[string]any{"type": "createProjectlessWorkspace", "prompt": "Build A polished, LOCAL coding agent please now"})
		if result["status"] != "ok" {
			t.Fatal(result)
		}
		path := result["payload"].(map[string]any)["result"].(map[string]any)["cwd"].(string)
		if filepath.Dir(filepath.Dir(path)) != root || filepath.Base(path) != []string{"build-a-polished-local-coding-agent", "build-a-polished-local-coding-agent-2"}[i] {
			t.Fatal("unexpected projectless path", path)
		}
		if err := os.Mkdir(filepath.Join(path, "empty"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(path, "fixture"), []byte("cross-restore"), 0600); err != nil {
			t.Fatal(err)
		}
		if runtime.GOOS != "windows" {
			if err := os.Symlink("fixture", filepath.Join(path, "link")); err != nil {
				t.Fatal(err)
			}
		}
		if got := worktreeRequest(t, writer, id+1, map[string]any{"type": "archiveProjectlessWorkspace", "path": path}); got["status"] != "ok" {
			t.Fatal(got)
		}
		if _, err := os.Lstat(path); !os.IsNotExist(err) {
			t.Fatal("workspace still live", err)
		}
		for j := 0; j < 2; j++ {
			got := worktreeRequest(t, reader, id+2+j, map[string]any{"type": "restoreProjectlessWorkspace", "path": path})
			if got["status"] != "ok" || got["payload"].(map[string]any)["result"].(map[string]any)["value"] != (j == 0) {
				t.Fatal("restore reply", got)
			}
		}
		if bytes, err := os.ReadFile(filepath.Join(path, "fixture")); err != nil || string(bytes) != "cross-restore" {
			t.Fatal("payload", err)
		}
		if info, err := os.Stat(filepath.Join(path, "empty")); err != nil || !info.IsDir() {
			t.Fatal("empty directory lost", err)
		}
		if runtime.GOOS != "windows" {
			if target, err := os.Readlink(filepath.Join(path, "link")); err != nil || target != "fixture" {
				t.Fatal("link", target, err)
			}
		}
	}
}

func TestRuntimeRestoresOnlyMissingProjectlessDirectories(t *testing.T) {
	home := t.TempDir()
	root := filepath.Join(home, ".goddard", "projects")
	store := storage.NewProjectlessStore(root)
	b := StableRuntimeBackend{Projectless: store}
	path, err := store.CreateWorkspace("build sample")
	if err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(path, "session.txt")
	if err := os.WriteFile(file, []byte("saved"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := store.ArchiveWorkspace(t.Context(), path); err != nil {
		t.Fatal(err)
	}
	if err := b.ensureRuntimeDirectory(t.Context(), path); err != nil {
		t.Fatal(err)
	}
	if got, err := os.ReadFile(file); err != nil || string(got) != "saved" {
		t.Fatalf("archive contents %q: %v", got, err)
	}
	empty := filepath.Join(root, "2026-12-31", "empty")
	if err := b.ensureRuntimeDirectory(t.Context(), empty); err != nil {
		t.Fatal(err)
	}
	if info, err := os.Stat(empty); err != nil || !info.IsDir() {
		t.Fatalf("missing empty workspace: %v", err)
	}
	missing := filepath.Join(home, "ordinary")
	if err := b.ensureRuntimeDirectory(t.Context(), missing); err == nil {
		t.Fatal("missing checkout accepted")
	}
	if _, err := os.Stat(missing); !os.IsNotExist(err) {
		t.Fatal("ordinary checkout was recreated")
	}
	if err := b.ensureRuntimeDirectory(t.Context(), file); err == nil {
		t.Fatal("existing file accepted as a workspace")
	}
}
