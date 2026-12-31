//go:build darwin || linux

package backend

import (
	"os"
	"path/filepath"
	"testing"
)

func TestPackagedComputerResources(t *testing.T) {
	for _, tc := range []struct{ platform, app, repl, resources string }{
		{"darwin", "Goddard.app/Contents/MacOS/Goddard", "Goddard.app/Contents/Resources/goddard_js_repl", "Goddard.app/Contents/Resources"},
		{"linux", "bin/goddard", "bin/goddard_js_repl", "share/goddard"},
		{"linux", "portable/goddard", "portable/goddard_js_repl", "portable/resources"},
	} {
		t.Run(tc.platform, func(t *testing.T) {
			root := t.TempDir()
			app := filepath.Join(root, tc.app)
			repl := filepath.Join(root, tc.repl)
			skill := filepath.Join(root, tc.resources, "skills", "goddard-computer-use", "SKILL.md")
			write := func(path string, mode os.FileMode) {
				if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(path, []byte("fixture"), mode); err != nil {
					t.Fatal(err)
				}
			}
			write(repl, 0700)
			write(skill, 0600)
			helper := ""
			if tc.platform == "linux" {
				helper = filepath.Join(filepath.Dir(app), "goddard_computer_use")
				write(helper, 0700)
				if _, err := packagedComputerResources(app, tc.platform); err == nil {
					t.Fatal("accepted missing driver SDK")
				}
				write(filepath.Join(filepath.Dir(app), "libcua_driver_sdk.so"), 0600)
			}
			paths, err := packagedComputerResources(app, tc.platform)
			if err != nil || paths.repl != repl || paths.skill != skill || paths.helper != helper {
				t.Fatal(paths, err)
			}
			if err = os.Chmod(repl, 0600); err != nil {
				t.Fatal(err)
			}
			if _, err = packagedComputerResources(app, tc.platform); err == nil {
				t.Fatal("non-executable kernel accepted")
			}
			if _, err = packagedComputerResources(tc.app, tc.platform); err == nil {
				t.Fatal("relative desktop path accepted")
			}
		})
	}
}
