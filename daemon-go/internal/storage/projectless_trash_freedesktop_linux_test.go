package storage

import (
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestFreedesktopTrashStoresRestorableInfoAndAvoidsCollisions(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	trash := filepath.Join(root, "home", "Trash")
	now := time.Date(2026, 12, 16, 12, 34, 56, 0, time.Local)
	move := func(parent string) {
		t.Helper()
		src := filepath.Join(root, parent, "a b#é")
		if err := os.MkdirAll(src, 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(src, "data"), []byte("synthetic"), 0600); err != nil {
			t.Fatal(err)
		}
		if err := freedesktopTrash(src, trash, []string{root}, 123, now); err != nil {
			t.Fatal(err)
		}
		if _, err := os.Stat(src); !os.IsNotExist(err) {
			t.Fatalf("source remains: %v", err)
		}
	}
	move("one")
	move("two")
	for i, name := range []string{"a b#é", "a b#é.2"} {
		data, err := os.ReadFile(filepath.Join(trash, "files", name, "data"))
		if err != nil || string(data) != "synthetic" {
			t.Fatalf("payload %d: %q %v", i, data, err)
		}
		meta, err := os.ReadFile(filepath.Join(trash, "info", name+".trashinfo"))
		if err != nil {
			t.Fatal(err)
		}
		source := filepath.Join(root, []string{"one", "two"}[i], "a b#é")
		if !strings.Contains(string(meta), "Path="+encodeTrashPath(source)+"\n") || !strings.Contains(string(meta), "DeletionDate=2026-12-16T12:34:56\n") {
			t.Fatalf("metadata %q", meta)
		}
	}
	if encodeTrashPath("/a b/#é") != "/a%20b/%23%C3%A9" {
		t.Fatal("unexpected URI encoding")
	}
}

func TestFreedesktopTrashSelectsMountAndPreservesSharedData(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	mount := filepath.Join(root, "mounted")
	shared := filepath.Join(mount, ".Trash")
	perUser := filepath.Join(shared, "123")
	if err := os.MkdirAll(perUser, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(shared, os.ModeSticky|0777); err != nil {
		t.Fatal(err)
	}
	src := filepath.Join(mount, "project")
	if err := os.MkdirAll(src, 0755); err != nil {
		t.Fatal(err)
	}
	if err := freedesktopTrash(src, filepath.Join(root, "home", "Trash"), []string{root, mount}, 123, time.Now()); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(perUser, "files", "project")); err != nil {
		t.Fatalf("wrong mount Trash: %v", err)
	}
	if _, err := os.Stat(filepath.Join(root, "home", "Trash")); !os.IsNotExist(err) {
		t.Fatalf("home Trash was touched: %v", err)
	}
}

func TestLinuxMountInfoParserAndBoundaries(t *testing.T) {
	mounts := parseLinuxMountInfo("1 0 0:1 / / rw - x x rw\n2 1 0:2 / /mnt/a\\040b rw - x x rw\n3 1 0:3 / /mnt/archive rw - x x rw\n")
	if got := containingMount("/mnt/a b/task", mounts); got != "/mnt/a b" {
		t.Fatalf("escaped mount: %q", got)
	}
	if got := containingMount("/mnt/archive-other/task", mounts); got != "/" {
		t.Fatalf("prefix collision: %q", got)
	}
}

func TestLinuxTrashUsesIsolatedXDG(t *testing.T) {
	root := t.TempDir()
	t.Setenv("XDG_DATA_HOME", filepath.Join(root, "data"))
	source := filepath.Join(root, "workspace")
	if err := os.MkdirAll(source, 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "file"), []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := trashProjectlessWorkspace(source); err != nil {
		t.Fatal(err)
	}
	trash := filepath.Join(root, "data", "Trash")
	if data, err := os.ReadFile(filepath.Join(trash, "files", "workspace", "file")); err != nil || string(data) != "fixture" {
		t.Fatalf("trashed payload %q: %v", data, err)
	}
	if _, err := os.Stat(filepath.Join(trash, "info", "workspace.trashinfo")); err != nil {
		t.Fatalf("missing restore metadata: %v", err)
	}
	if _, err := os.Stat(source); !os.IsNotExist(err) {
		t.Fatalf("source remains: %v", err)
	}
}

func TestFreedesktopCrossDeviceCopiesBeforeRemovingOriginal(t *testing.T) {
	root := t.TempDir()
	other, err := os.MkdirTemp("/dev/shm", "goddard-trash-test-")
	if err != nil {
		t.Skip("no isolated second filesystem")
	}
	defer os.RemoveAll(other)
	a, err := os.Stat(root)
	if err != nil {
		t.Fatal(err)
	}
	b, err := os.Stat(other)
	if err != nil {
		t.Fatal(err)
	}
	if a.Sys().(*syscall.Stat_t).Dev == b.Sys().(*syscall.Stat_t).Dev {
		t.Skip("no second filesystem")
	}
	src := filepath.Join(root, "workspace")
	if err := os.MkdirAll(filepath.Join(src, "nested"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(src, "nested", "keep"), []byte("fixture"), 0640); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("nested/keep", filepath.Join(src, "link")); err != nil {
		t.Fatal(err)
	}
	trash := filepath.Join(other, "Trash")
	if err := moveToFreedesktopTrash(src, trash, time.Now()); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(src); !os.IsNotExist(err) {
		t.Fatalf("original remains: %v", err)
	}
	data, err := os.ReadFile(filepath.Join(trash, "files", "workspace", "nested", "keep"))
	if err != nil || string(data) != "fixture" {
		t.Fatalf("copied content %q: %v", data, err)
	}
	if info, err := os.Stat(filepath.Join(trash, "files", "workspace", "nested", "keep")); err != nil || info.Mode().Perm() != 0640 {
		t.Fatalf("file permissions: %v %v", info, err)
	}
	if target, err := os.Readlink(filepath.Join(trash, "files", "workspace", "link")); err != nil || target != "nested/keep" {
		t.Fatalf("symlink %q: %v", target, err)
	}
	if _, err := os.Stat(filepath.Join(trash, "info", "workspace.trashinfo")); err != nil {
		t.Fatalf("missing restore metadata: %v", err)
	}
}

func TestFreedesktopCrossDeviceCopyFailureKeepsOriginal(t *testing.T) {
	root := t.TempDir()
	other, err := os.MkdirTemp("/dev/shm", "goddard-trash-test-")
	if err != nil {
		t.Skip("no isolated second filesystem")
	}
	defer os.RemoveAll(other)
	a, _ := os.Stat(root)
	b, _ := os.Stat(other)
	if a.Sys().(*syscall.Stat_t).Dev == b.Sys().(*syscall.Stat_t).Dev {
		t.Skip("no second filesystem")
	}
	src := filepath.Join(root, "workspace")
	if err := os.Mkdir(src, 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(src, "keep"), []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := syscall.Mkfifo(filepath.Join(src, "pipe"), 0600); err != nil {
		t.Fatal(err)
	}
	trash := filepath.Join(other, "Trash")
	if err := moveToFreedesktopTrash(src, trash, time.Now()); err == nil {
		t.Fatal("unsupported file accepted")
	}
	if _, err := os.Stat(filepath.Join(src, "keep")); err != nil {
		t.Fatalf("original lost: %v", err)
	}
	if _, err := os.Stat(filepath.Join(trash, "info", "workspace.trashinfo")); !os.IsNotExist(err) {
		t.Fatalf("stale metadata: %v", err)
	}
	if _, err := os.Stat(filepath.Join(trash, "files", "workspace")); !os.IsNotExist(err) {
		t.Fatalf("partial copy remains: %v", err)
	}
}

func TestFreedesktopCrossDeviceRemovalFailureKeepsRestorableCopy(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("needs an unprivileged user")
	}
	root := t.TempDir()
	other, err := os.MkdirTemp("/dev/shm", "goddard-trash-test-")
	if err != nil {
		t.Skip("no isolated second filesystem")
	}
	defer os.RemoveAll(other)
	a, _ := os.Stat(root)
	b, _ := os.Stat(other)
	if a.Sys().(*syscall.Stat_t).Dev == b.Sys().(*syscall.Stat_t).Dev {
		t.Skip("no second filesystem")
	}
	src := filepath.Join(root, "workspace")
	if err := os.Mkdir(src, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(src, "keep"), []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(src, 0500); err != nil {
		t.Fatal(err)
	}
	defer os.Chmod(src, 0700)
	trash := filepath.Join(other, "Trash")
	if err := moveToFreedesktopTrash(src, trash, time.Now()); err == nil {
		t.Fatal("expected original removal failure")
	}
	if data, err := os.ReadFile(filepath.Join(trash, "files", "workspace", "keep")); err != nil || string(data) != "fixture" {
		t.Fatalf("copied data lost: %q %v", data, err)
	}
	if _, err := os.Stat(filepath.Join(trash, "info", "workspace.trashinfo")); err != nil {
		t.Fatalf("restore metadata lost: %v", err)
	}
	if _, err := os.Stat(filepath.Join(src, "keep")); err != nil {
		t.Fatalf("original unexpectedly removed: %v", err)
	}
}
