//go:build darwin || linux

package storage

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestFreedesktopTrashPreservesLinkedSkillSource(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	source, install, trash := filepath.Join(root, "source"), filepath.Join(root, "install"), filepath.Join(root, "Trash")
	if err := os.Mkdir(source, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(source, install); err != nil {
		t.Fatal(err)
	}
	if err := freedesktopTrash(install, trash, []string{root}, 123, time.Now()); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(source); err != nil {
		t.Fatal("trashed the source of a linked skill")
	}
	if _, err := os.Lstat(install); !os.IsNotExist(err) {
		t.Fatal("link remains installed")
	}
	if dest, err := os.Readlink(filepath.Join(trash, "files", "install")); err != nil || dest != source {
		t.Fatal("link is not recoverable")
	}
}
