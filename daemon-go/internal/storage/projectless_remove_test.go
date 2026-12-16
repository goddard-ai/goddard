package storage

import (
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestProjectlessRemovalProtectsOwnedRootsAndUsesTrash(t *testing.T) {
	home := t.TempDir()
	app := filepath.Join(home, ".goddard")
	root := filepath.Join(app, "projects")
	store := NewProjectlessStore(root)
	moved := []string{}
	store.trash = func(path string) error { moved = append(moved, path); return nil }
	paths := []string{filepath.Join(root, "2026-12-16", "modern"), filepath.Join(app, "2026-12-16", "legacy"), filepath.Join(home, ".waku", "projects", "2026-12-16", "old"), filepath.Join(home, ".waku", "2026-12-16", "dated")}
	for _, path := range paths {
		if err := os.MkdirAll(path, 0755); err != nil {
			t.Fatal(err)
		}
		_, archive, err := store.workspaceLocation(path)
		if err != nil {
			t.Fatal(err)
		}
		if err = os.MkdirAll(filepath.Dir(archive), 0755); err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(archive, []byte("synthetic"), 0600); err != nil {
			t.Fatal(err)
		}
		if err = store.RemoveWorkspace(path); err != nil {
			t.Fatal(err)
		}
		if _, err = os.Stat(archive); !os.IsNotExist(err) {
			t.Fatalf("archive still present: %v", err)
		}
		if _, err = os.Stat(path); err != nil {
			t.Fatalf("test Trash should not touch data: %v", err)
		}
	}
	if len(moved) != len(paths) {
		t.Fatalf("Trash calls: %v", moved)
	}
	for i, path := range paths {
		if moved[i] != path {
			t.Fatalf("Trash path %q", moved[i])
		}
	}
	for _, path := range []string{root, app, home, filepath.Join(home, ".waku"), filepath.Join(home, "outside"), root + "/../outside", "relative"} {
		if err := store.RemoveWorkspace(path); err == nil {
			t.Fatalf("accepted %q", path)
		}
	}
	missing := filepath.Join(root, "2026-12-16", "missing")
	if err := store.RemoveWorkspace(missing); err != nil {
		t.Fatalf("missing workspace: %v", err)
	}
	if len(moved) != len(paths) {
		t.Fatal("invalid or absent path reached Trash")
	}
}

func TestProjectlessRemovalRejectsSymlinkEscapesAndPreservesFailures(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("symlinks need elevated privileges")
	}
	home := t.TempDir()
	app := filepath.Join(home, ".goddard")
	root := filepath.Join(app, "projects")
	if err := os.MkdirAll(root, 0755); err != nil {
		t.Fatal(err)
	}
	outside := t.TempDir()
	if err := os.WriteFile(filepath.Join(outside, "keep"), []byte("outside"), 0600); err != nil {
		t.Fatal(err)
	}
	store := NewProjectlessStore(root)
	calls := 0
	store.trash = func(string) error { calls++; return errors.New("injected") }
	link := filepath.Join(root, "linked")
	if err := os.Symlink(outside, link); err != nil {
		t.Fatal(err)
	}
	if err := store.RemoveWorkspace(link); err == nil {
		t.Fatal("accepted linked workspace")
	}
	if err := store.RemoveWorkspace(filepath.Join(link, "nested")); err == nil {
		t.Fatal("accepted linked ancestor")
	}
	if calls != 0 {
		t.Fatal("symlink reached Trash")
	}
	if _, err := os.Stat(filepath.Join(outside, "keep")); err != nil {
		t.Fatalf("outside data lost: %v", err)
	}
	real := filepath.Join(root, "2026-12-16", "task")
	if err := os.MkdirAll(real, 0755); err != nil {
		t.Fatal(err)
	}
	if err := store.RemoveWorkspace(real); err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("Trash error: %v", err)
	}
	if _, err := os.Stat(real); err != nil {
		t.Fatalf("failed Trash lost workspace: %v", err)
	}
}

func TestProjectlessRemovalRefusesLinkedArchiveDirectory(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("symlinks need elevated privileges")
	}
	home := t.TempDir()
	app := filepath.Join(home, ".goddard")
	root := filepath.Join(app, "projects")
	workspace := filepath.Join(root, "2026-12-16", "task")
	if err := os.MkdirAll(workspace, 0755); err != nil {
		t.Fatal(err)
	}
	external := t.TempDir()
	if err := os.MkdirAll(filepath.Join(external, "2026-12-16"), 0755); err != nil {
		t.Fatal(err)
	}
	archive := filepath.Join(external, "2026-12-16", "task.zip")
	if err := os.WriteFile(archive, []byte("owned elsewhere"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(external, filepath.Join(app, "archives")); err != nil {
		t.Fatal(err)
	}
	store := NewProjectlessStore(root)
	called := false
	store.trash = func(string) error { called = true; return nil }
	if err := store.RemoveWorkspace(workspace); err == nil {
		t.Fatal("accepted a linked archive directory")
	}
	if called {
		t.Fatal("moved workspace after archive validation failed")
	}
	if _, err := os.Stat(archive); err != nil {
		t.Fatalf("external archive was removed: %v", err)
	}
}
