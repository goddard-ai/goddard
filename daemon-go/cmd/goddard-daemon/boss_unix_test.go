//go:build darwin || linux

package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestBundledBossAgentHelper(t *testing.T) {
	for _, layout := range []struct{ name, daemon, helper string }{
		{"archive", "bin/goddard-daemon", "bin/goddard-agent"},
		{"app", "Contents/MacOS/goddard-daemon", "Contents/Resources/goddard-agent"},
	} {
		t.Run(layout.name, func(t *testing.T) {
			root := t.TempDir()
			executable := filepath.Join(root, layout.daemon)
			got, err := bundledBossAgentHelper(executable)
			if err != nil || got != "" {
				t.Fatalf("absent helper = %q, %v", got, err)
			}
			want := filepath.Join(root, layout.helper)
			if err = os.MkdirAll(filepath.Dir(want), 0700); err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(want, nil, 0700); err != nil {
				t.Fatal(err)
			}
			got, err = bundledBossAgentHelper(executable)
			if err != nil || got != want {
				t.Fatalf("helper = %q, %v, want %q", got, err, want)
			}
		})
	}
}
