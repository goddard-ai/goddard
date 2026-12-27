//go:build darwin && cgo

package backend

import (
	"os"
	"path/filepath"
	"testing"
)

func TestComputerBundleUpdateAndStagedFallback(t *testing.T) {
	root := t.TempDir()
	app := filepath.Join(root, "Contents", "MacOS", "Example")
	source := filepath.Join(root, "Contents", "Helpers", "Example Computer Use.app")
	key := filepath.Join(source, helperFingerprint)
	if err := os.MkdirAll(filepath.Dir(key), 0700); err != nil {
		t.Fatal(err)
	}
	install := func(build string) string {
		if build != "" {
			if err := os.WriteFile(key, []byte(build), 0600); err != nil {
				t.Fatal(err)
			}
		}
		helper, err := installComputerHelper(t.Context(), app, root)
		if err != nil {
			t.Fatal(err)
		}
		return helper
	}
	first := install("aaaa1111")
	versions := filepath.Join(root, "Computer Use")
	legacy := filepath.Join(versions, "Example Computer Use.app")
	staging := filepath.Join(versions, ".install-leftover.app")
	other := filepath.Join(versions, "unrelated")
	for _, dir := range []string{legacy, staging, other} {
		if err := os.MkdirAll(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	second := install("bbbb2222")
	if first == second {
		t.Fatal("reused old version")
	}
	for _, path := range []string{legacy, filepath.Join(versions, "aaaa1111")} {
		if _, err := os.Stat(path); !os.IsNotExist(err) {
			t.Fatal("stale helper", path)
		}
	}
	for _, path := range []string{staging, other, filepath.Join(versions, "bbbb2222")} {
		if _, err := os.Stat(path); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.Rename(source, source+".old"); err != nil {
		t.Fatal(err)
	}
	if got := install(""); got != second {
		t.Fatal("lost staged bundle", got)
	}
	self, err := os.Executable()
	if err != nil || !computerBundleBusy(filepath.Dir(self)) {
		t.Fatal("failed to detect running binary", err)
	}
}
