package providers

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestFastProbeUsesCacheAndOverride(t *testing.T) {
	root := t.TempDir()
	binary := filepath.Join(root, "custom")
	if err := os.WriteFile(binary, []byte("provider"), 0600); err != nil {
		t.Fatal(err)
	}
	cached := newModel("cached-model", "Cached model")
	cached.IsDefault = true
	if err := WriteCachedModels(root, "codex", []Model{cached}); err != nil {
		t.Fatal(err)
	}
	config := FastProbeConfig{Environment: SearchEnvironment{Home: root}, CacheDir: root}
	probe, err := config.FastProbe("codex", &binary)
	if err != nil || !probe.Installed || probe.Path == nil || *probe.Path != binary || len(probe.Models) != 1 || probe.Models[0].ID != cached.ID || !probe.Models[0].IsDefault {
		t.Fatalf("cached probe: %+v %v", probe, err)
	}
	missing := filepath.Join(root, "missing")
	probe, err = config.FastProbe("codex", &missing)
	if err != nil || probe.Installed || probe.Path != nil || probe.Models[0].ID != cached.ID || !probe.Models[0].IsDefault {
		t.Fatalf("missing override: %+v %v", probe, err)
	}
}

func TestFastProbeRequiresShellLookupForSearchMiss(t *testing.T) {
	root := t.TempDir()
	config := FastProbeConfig{Environment: SearchEnvironment{Home: root}}
	if _, exists := config.Environment.FindExecutable("agy"); exists {
		t.Skip("system antigravity binary prevents an isolated search miss")
	}
	if _, err := config.FastProbe("antigravity", nil); err == nil {
		t.Fatal("shell miss claimed without shell lookup")
	}
	config.ShellLookup = func(provider, command string) (string, bool, error) {
		if provider != "antigravity" || command != "agy" {
			t.Fatalf("unexpected lookup: %s %s", provider, command)
		}
		return "", false, errors.New("shell unavailable")
	}
	if _, err := config.FastProbe("antigravity", nil); err == nil {
		t.Fatal("shell failure was hidden")
	}
	config.ShellLookup = func(_, _ string) (string, bool, error) { return "/shell/agy", true, nil }
	probe, err := config.FastProbe("antigravity", nil)
	if err != nil || !probe.Installed || probe.Path == nil || *probe.Path != "/shell/agy" {
		t.Fatalf("shell probe: %+v %v", probe, err)
	}
}
