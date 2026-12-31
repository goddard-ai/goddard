//go:build darwin || linux

package backend

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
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

func TestComputerSavedLaunchRequiresOptIn(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	calls := 0
	cfg := &StableStartConfig{launchComputer: func(_ context.Context, cwd string) (*computerKernel, string, error) {
		calls++
		return &computerKernel{cwd: cwd}, "fixture-skill", nil
	}}
	runtime := StableRuntimeBackend{Start: cfg, Sessions: live}
	for _, tc := range []struct {
		doc     string
		enabled bool
	}{
		{`{}`, false},
		{`{"computer_use_enabled":true}`, false},
		{`{"computer_use_experiment_enabled":true}`, false},
		{`{"computer_use_enabled":true,"computer_use_experiment_enabled":true}`, true},
	} {
		settings := CandidateSettingsBackend{Read: func() ([]byte, error) { return []byte(tc.doc), nil }}
		cfg.SavedComputerUse = settings.SavedComputerUse
		enabled, err := cfg.SavedComputerUse()
		if err != nil || enabled != tc.enabled {
			t.Fatal("incorrect cold launch grant")
		}
		original := &storage.StableAgentLaunch{DeveloperInstructions: "existing"}
		opts := storage.StableAdmissionOptions{Provider: "codex", CWD: "fixture-cwd", ComputerUse: enabled, AgentLaunch: original}
		k, err := runtime.prepareComputer(t.Context(), fixtureID, &opts, nil)
		if err != nil || (k != nil) != tc.enabled || opts.ComputerUse || original.DeveloperInstructions != "existing" {
			t.Fatalf("unexpected launch %v", err)
		}
		if tc.enabled && (!strings.Contains(opts.AgentLaunch.DeveloperInstructions, "fixture-skill") || k.cwd != "fixture-cwd") {
			t.Fatal("missing launch context")
		}
	}
	for _, opts := range []storage.StableAdmissionOptions{{Sandbox: true}, {Ephemeral: true}, {BossCoordinator: true}} {
		opts.ComputerUse = true
		if k, err := runtime.prepareComputer(t.Context(), fixtureID, &opts, nil); err != nil || k != nil {
			t.Fatal("unauthorized launch")
		}
	}
	if calls != 1 {
		t.Fatal("unexpected helper launch")
	}
}
