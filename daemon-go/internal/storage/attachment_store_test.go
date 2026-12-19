package storage

import (
	"bytes"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

func TestAttachmentImportSizeBoundary(t *testing.T) {
	const limit = 32 * 1024 * 1024
	store := NewAttachmentStore(t.TempDir())
	payload := make([]byte, limit+1)
	attachment, err := store.Import("boundary.bin", false, []AttachmentEntry{{Data: payload[:limit]}})
	if err != nil {
		t.Fatalf("maximum-size attachment rejected: %v", err)
	}
	info, err := os.Stat(attachment.Path)
	if err != nil || info.Size() != limit {
		t.Fatalf("maximum-size attachment: %v %v", info, err)
	}
	if _, err = store.Import("too-large.bin", false, []AttachmentEntry{{Data: payload}}); err == nil {
		t.Fatal("attachment above maximum size accepted")
	}
}

func TestAttachmentDirectoryAggregateSizeBoundary(t *testing.T) {
	const limit = 32 * 1024 * 1024
	store := NewAttachmentStore(t.TempDir())
	part := make([]byte, limit/2+1)
	entries := []AttachmentEntry{
		{RelativePath: "first", Data: part[:limit/2]},
		{RelativePath: "nested/second", Data: part[:limit/2]},
	}
	if _, err := store.Import("directory", true, entries); err != nil {
		t.Fatalf("maximum-size directory rejected: %v", err)
	}
	entries[1].Data = part
	if _, err := store.Import("too-large", true, entries); err == nil {
		t.Fatal("directory above aggregate size limit accepted")
	}
}

func TestAttachmentSnapshotsPreserveOriginalAndLegacyReads(t *testing.T) {
	root := t.TempDir()
	store := NewAttachmentStore(root)
	file, err := store.Import("notes.txt", false, []AttachmentEntry{{Data: []byte("original")}})
	if err != nil {
		t.Fatal(err)
	}
	if file.IsDir || !strings.HasPrefix(file.Reference, "waku-attachment:v2:") {
		t.Fatalf("file metadata: %+v", file)
	}
	if err = os.WriteFile(file.Path, []byte("provider edit"), 0600); err != nil {
		t.Fatal(err)
	}
	data, err := store.Read(file.Reference, file.Path)
	if err != nil || string(data) != "original" {
		t.Fatalf("archive changed: %q %v", data, err)
	}
	id := strings.TrimPrefix(file.Reference, "waku-attachment:v2:")
	archive := filepath.Join(root, "attachments", id, "archive", "notes.txt")
	info, err := os.Stat(archive)
	if err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS != "windows" && info.Mode().Perm()&0222 != 0 {
		t.Fatal("archive remains writable")
	}
	if err = os.Remove(file.Path); err != nil {
		t.Fatal(err)
	}
	data, err = store.Read(file.Reference, file.Path)
	if err != nil || string(data) != "original" {
		t.Fatalf("missing working file: %q %v", data, err)
	}
	dir, err := store.Import("folder", true, []AttachmentEntry{{RelativePath: "nested/a.txt", Data: []byte("first")}, {RelativePath: "nested/b.txt", Data: []byte("second")}})
	if err != nil || !dir.IsDir {
		t.Fatalf("directory: %+v %v", dir, err)
	}
	working := filepath.Join(dir.Path, "nested", "a.txt")
	if err = os.WriteFile(working, []byte("changed"), 0600); err != nil {
		t.Fatal(err)
	}
	data, err = NewAttachmentStore(root).Read(dir.Reference, working)
	if err != nil || string(data) != "first" {
		t.Fatalf("directory archive: %q %v", data, err)
	}
	legacyID := "00000000-0000-4000-8000-000000000111"
	legacy := filepath.Join(root, "attachments", legacyID, "working")
	if err = os.MkdirAll(filepath.Dir(legacy), 0755); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(legacy, []byte("legacy"), 0600); err != nil {
		t.Fatal(err)
	}
	data, err = store.Read("waku-attachment:"+legacyID, legacy)
	if err != nil || string(data) != "legacy" {
		t.Fatalf("legacy: %q %v", data, err)
	}
	if _, err = store.Read(file.Reference, legacy); err == nil {
		t.Fatal("cross-reference read allowed")
	}
	if _, err = store.Read("waku-attachment:"+legacyID, working); err == nil {
		t.Fatal("legacy reference accepted another directory")
	}
	cutoff := time.Now().Add(-time.Minute)
	old := cutoff.Add(-time.Hour)
	for _, path := range []string{filepath.Dir(legacy), filepath.Dir(filepath.Dir(dir.Path))} {
		if err := os.Chtimes(path, old, old); err != nil {
			t.Fatal(err)
		}
	}
	live := map[string]struct{}{dir.Reference: {}, "waku-attachment:" + legacyID: {}}
	if err := sweepAttachments(filepath.Join(root, "attachments"), live, cutoff); err != nil {
		t.Fatal(err)
	}
	if data, err := store.Read("waku-attachment:"+legacyID, legacy); err != nil || string(data) != "legacy" {
		t.Fatalf("legacy after sweep: %q %v", data, err)
	}
	if data, err := store.Read(dir.Reference, working); err != nil || string(data) != "first" {
		t.Fatalf("directory after sweep: %q %v", data, err)
	}
	if _, err = store.Read(dir.Reference, dir.Path+string(filepath.Separator)+".."+string(filepath.Separator)+"archive"+string(filepath.Separator)+"a.txt"); err == nil {
		t.Fatal("parent traversal allowed")
	}
}

func TestAttachmentImportValidatesAndFollowsTopLevelSymlink(t *testing.T) {
	root := t.TempDir()
	store := NewAttachmentStore(root)
	for _, name := range []string{"", ".", "..", "../secret", "folder/file"} {
		if _, err := store.Import(name, false, []AttachmentEntry{{Data: []byte("x")}}); err == nil {
			t.Fatalf("accepted name %q", name)
		}
	}
	for _, path := range []string{"", ".", "../secret", "/absolute", "a/../b"} {
		if _, err := store.Import("dir", true, []AttachmentEntry{{RelativePath: path, Data: []byte("x")}}); err == nil {
			t.Fatalf("accepted relative path %q", path)
		}
	}
	if _, err := store.Import("large", false, []AttachmentEntry{{Data: bytes.Repeat([]byte{'x'}, maxAttachmentBytes+1)}}); err == nil {
		t.Fatal("accepted oversized file")
	}
	if _, err := store.ImportPath("relative"); err == nil {
		t.Fatal("accepted relative import path")
	}
	if runtime.GOOS == "windows" {
		return
	}
	source := filepath.Join(t.TempDir(), "source.txt")
	if err := os.WriteFile(source, []byte("before"), 0600); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(filepath.Dir(source), "link")
	if err := os.Symlink(source, link); err != nil {
		t.Fatal(err)
	}
	stored, err := store.ImportPath(link)
	if err != nil || stored.Name != "source.txt" || stored.IsDir {
		t.Fatalf("top-level link: %+v %v", stored, err)
	}
	if data, err := os.ReadFile(stored.Path); err != nil || string(data) != "before" {
		t.Fatalf("working copy: %q %v", data, err)
	}
	if err = os.WriteFile(source, []byte("after"), 0600); err != nil {
		t.Fatal(err)
	}
	data, err := store.Read(stored.Reference, stored.Path)
	if err != nil || string(data) != "before" {
		t.Fatalf("source edit changed archive: %q %v", data, err)
	}
}

func TestAttachmentSweepRetainsLiveAndRecentCopies(t *testing.T) {
	root := t.TempDir()
	store := NewAttachmentStore(root)
	cutoff := time.Now().Add(-time.Minute)
	old := cutoff.Add(-time.Hour)
	live := make(map[string]struct{})
	paths := make(map[string]string)
	checkCopies := func(path, name string) {
		t.Helper()
		for _, copyDir := range []string{"archive", "working"} {
			data, err := os.ReadFile(filepath.Join(path, copyDir, name+".txt"))
			if err != nil || string(data) != name {
				t.Fatalf("%s %s: %q %v", name, copyDir, data, err)
			}
		}
	}
	for _, name := range []string{"keep", "remove", "recent"} {
		file, err := store.Import(name+".txt", false, []AttachmentEntry{{Data: []byte(name)}})
		if err != nil {
			t.Fatal(err)
		}
		path := filepath.Dir(filepath.Dir(file.Path))
		paths[name] = path
		checkCopies(path, name)
		if name == "keep" {
			live[file.Reference] = struct{}{}
		}
		if name != "recent" {
			if err := os.Chtimes(path, old, old); err != nil {
				t.Fatal(err)
			}
		}
	}
	if err := sweepAttachments(filepath.Join(root, "attachments"), live, cutoff); err != nil {
		t.Fatal(err)
	}
	checkCopies(paths["keep"], "keep")
	checkCopies(paths["recent"], "recent")
	if _, err := os.Stat(paths["remove"]); !os.IsNotExist(err) {
		t.Fatalf("expired attachment directory: %v", err)
	}
}
