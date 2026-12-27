package storage

import (
	"archive/zip"
	"context"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func TestProjectlessWorkspaceLifecycle(t *testing.T) {
	home := filepath.Join(t.TempDir(), ".goddard")
	store := NewProjectlessStore(filepath.Join(home, "projects"))
	old := filepath.Join(home, "2026-08-08", "example")
	if err := os.MkdirAll(old, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(old, "file"), []byte("preserve"), 0600); err != nil {
		t.Fatal(err)
	}
	path, err := store.MigrateWorkspace(old)
	if err != nil || path != filepath.Join(store.root, "2026-08-08", "example") {
		t.Fatal(path, err)
	}
	cancelled, cancel := context.WithCancel(t.Context())
	cancel()
	if err := store.ArchiveWorkspace(cancelled, path); err == nil {
		t.Fatal("cancelled archive succeeded")
	}
	if data, err := os.ReadFile(filepath.Join(path, "file")); err != nil || string(data) != "preserve" {
		t.Fatal("cancel lost live contents")
	}
	if err := store.ArchiveWorkspace(t.Context(), path); err != nil {
		t.Fatal(err)
	}
	other, err := store.allocateWorkspace("2026-08-08", "example", "")
	if err != nil || other != path+"-2" {
		t.Fatal("archived name reused", other, err)
	}
	if ok, err := store.RestoreWorkspace(t.Context(), path); err != nil || !ok {
		t.Fatal(ok, err)
	}
	if data, err := os.ReadFile(filepath.Join(path, "file")); err != nil || string(data) != "preserve" {
		t.Fatal("bad restore")
	}
	empty := filepath.Join(store.root, "empty")
	if ok, err := store.RestoreWorkspace(t.Context(), empty); err != nil || !ok {
		t.Fatal(ok, err)
	}
	if err := store.ArchiveWorkspace(t.Context(), empty); err != nil {
		t.Fatal(err)
	}
	if err := store.RemoveWorkspace(empty); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(home, "archives", "empty.zip")); !os.IsNotExist(err) {
		t.Fatal("archive survived deletion")
	}
	if err := store.ArchiveWorkspace(t.Context(), home); err == nil {
		t.Fatal("root capture permitted")
	}
}

func TestProjectlessRejectsUnsafeArchive(t *testing.T) {
	home := t.TempDir()
	store := NewProjectlessStore(filepath.Join(home, "projects"))
	path := filepath.Join(store.root, "example")
	archive := filepath.Join(home, "archives", "example.zip")
	if err := os.Mkdir(filepath.Dir(archive), 0700); err != nil {
		t.Fatal(err)
	}
	for _, kind := range []string{"corrupt", "parent", "symlink"} {
		if kind == "symlink" && runtime.GOOS == "windows" {
			continue
		}
		f, err := os.Create(archive)
		if err != nil {
			t.Fatal(err)
		}
		if kind != "corrupt" {
			w := zip.NewWriter(f)
			if kind == "parent" {
				if _, err := w.Create("../escaped"); err != nil {
					t.Fatal(err)
				}
			} else {
				link := &zip.FileHeader{Name: "link"}
				link.SetMode(os.ModeSymlink | 0777)
				out, err := w.CreateHeader(link)
				if err != nil {
					t.Fatal(err)
				}
				if _, err := out.Write([]byte(home)); err != nil {
					t.Fatal(err)
				}
				if _, err := w.Create("link/escaped"); err != nil {
					t.Fatal(err)
				}
			}
			if err := w.Close(); err != nil {
				t.Fatal(err)
			}
		}
		if err := f.Close(); err != nil {
			t.Fatal(err)
		}
		if _, err := store.RestoreWorkspace(t.Context(), path); err == nil {
			t.Fatal("accepted", kind)
		}
		for _, name := range []string{path, filepath.Join(home, "escaped"), filepath.Join(store.root, "escaped")} {
			if _, err := os.Lstat(name); !os.IsNotExist(err) {
				t.Fatal("unexpected write", name)
			}
		}
		if _, err := os.Stat(archive); err != nil {
			t.Fatal("lost failed archive", err)
		}
	}
}
