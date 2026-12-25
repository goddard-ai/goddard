//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestProviderShellCandidateOrder(t *testing.T) {
	for _, tc := range []struct {
		inherited, account, platform string
		want                         []string
	}{
		{"/one", "/two", "darwin", []string{"/one", "/two", "/bin/zsh"}},
		{"/bin/bash", "/bin/bash", "linux", []string{"/bin/bash", "/bin/sh"}},
		{"", "/account", "linux", []string{"/account", "/bin/bash", "/bin/sh"}},
	} {
		if got := providerShellCandidates(tc.inherited, tc.account, tc.platform); !reflect.DeepEqual(got, tc.want) {
			t.Fatalf("unexpected shell candidate order: %v", got)
		}
	}
}

func TestProviderShellCandidateFallbackForCaptureAndLookup(t *testing.T) {
	root := t.TempDir()
	first, second, program := filepath.Join(root, "first"), filepath.Join(root, "second"), filepath.Join(root, "provider")
	log := filepath.Join(root, "attempts")
	t.Setenv("FIXTURE_SHELL_ATTEMPTS", log)
	t.Setenv("FIXTURE_SHELL_PROGRAM", program)
	if err := os.WriteFile(program, []byte("#!/bin/sh\nexit 0\n"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(first, []byte("#!/bin/sh\nprintf a >> \"$FIXTURE_SHELL_ATTEMPTS\"\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(second, []byte(`#!/bin/sh
printf b >> "$FIXTURE_SHELL_ATTEMPTS"
case "$*" in
  *"command -v"*) printf 'agy\000%s\000' "$FIXTURE_SHELL_PROGRAM" > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
  *) printf 'PATH=/fallback\000' > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
esac
`), 0700); err != nil {
		t.Fatal(err)
	}
	owner := &ProviderShellOwner{candidates: func() ([]string, error) { return []string{first, second}, nil }}
	snapshot, err := owner.snapshot(context.Background())
	if err != nil || len(snapshot.values) != 1 || snapshot.values[0] != "PATH=/fallback" {
		t.Fatal("shell candidate capture fallback failed")
	}
	if path, ok, err := owner.lookupCommand(context.Background(), snapshot.generation, "agy"); err != nil || !ok || path != program {
		t.Fatal("shell candidate lookup fallback failed")
	}
	if data, err := os.ReadFile(log); err != nil || string(data) != "aabaab" {
		t.Fatal("shell fallback attempts were not ordered")
	}
}

func TestProviderShellRealShells(t *testing.T) {
	if os.Getenv("GODDARD_SHELL_TEST_CHILD") == "1" {
		owner, err := NewProviderShellOwner(os.Getenv("SHELL"))
		if err != nil {
			t.Fatal("shell unavailable")
		}
		values, err := owner.Snapshot(context.Background())
		if err != nil {
			t.Fatal("shell capture failed")
		}
		found := false
		for _, value := range values {
			if value == "GODDARD_SHELL_TEST_MARKER=present" {
				found = true
			}
			if strings.HasPrefix(value, "GODDARD_SHELL_ENV_CAPTURE_FILE=") {
				t.Fatal("capture control leaked")
			}
		}
		if !found {
			t.Fatal("inherited shell value missing")
		}
		return
	}
	root := t.TempDir()
	for _, shell := range []string{"/bin/sh", "/bin/bash", "/bin/zsh"} {
		if info, err := os.Stat(shell); err != nil || !info.Mode().IsRegular() {
			continue
		}
		t.Run(filepath.Base(shell), func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
			defer cancel()
			cmd := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestProviderShellRealShells$")
			cmd.Env = []string{"HOME=" + root, "ZDOTDIR=" + root, "TMPDIR=" + root, "PATH=/usr/bin:/bin", "SHELL=" + shell, "GODDARD_SHELL_TEST_CHILD=1", "GODDARD_SHELL_TEST_MARKER=present"}
			if err := cmd.Run(); err != nil {
				t.Fatalf("isolated %s capture failed: %v", filepath.Base(shell), err)
			}
			if files, _ := filepath.Glob(filepath.Join(root, ".goddard-shell-*")); len(files) != 0 {
				t.Fatal("shell capture left temporary files")
			}
		})
	}
}

func TestProviderShellSnapshotFeedsProbeAndSurvivesFailedRefresh(t *testing.T) {
	root := t.TempDir()
	shellDir, inheritedDir := filepath.Join(root, "shell-bin"), filepath.Join(root, "inherited-bin")
	for _, dir := range []string{shellDir, inheritedDir} {
		if err := os.Mkdir(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	shell := filepath.Join(root, "shell")
	count := filepath.Join(root, "captures")
	t.Setenv("FIXTURE_PROVIDER_PATH", shellDir)
	t.Setenv("FIXTURE_CAPTURE_COUNT", count)
	writeShell := func(body string) {
		t.Helper()
		if err := os.WriteFile(shell, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	writeShell(`printf x >> "$FIXTURE_CAPTURE_COUNT"; printf 'untrusted profile noise\n'; printf 'PATH=%s\000FIXTURE_PROVIDER_VALUE=7.8\000GODDARD_SHELL_ENV_CAPTURE_FILE=ignored\000' "$FIXTURE_PROVIDER_PATH" > "$GODDARD_SHELL_ENV_CAPTURE_FILE"`)
	for _, item := range []struct{ dir, body string }{
		{shellDir, `test "$FIXTURE_PROVIDER_VALUE" = 7.8 || exit 1; printf 'tool 7.8\n'`},
		{inheritedDir, `printf 'tool 1.2\n'`},
	} {
		if err := os.WriteFile(filepath.Join(item.dir, "codex"), []byte("#!/bin/sh\n"+item.body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	errs := make(chan error, 16)
	for i := 0; i < cap(errs); i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			values, err := owner.Snapshot(context.Background())
			if err != nil {
				errs <- err
				return
			}
			if len(values) != 2 || !strings.HasPrefix(values[0], "PATH=") || values[1] != "FIXTURE_PROVIDER_VALUE=7.8" {
				errs <- fmt.Errorf("incorrect shell snapshot")
			}
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
	if data, err := os.ReadFile(count); err != nil || string(data) != "x" {
		t.Fatal("concurrent requests did not share a shell capture")
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{Environment: providers.SearchEnvironment{InheritedPath: &inheritedDir}}, Shell: owner}
	for _, override := range []any{nil, "codex"} {
		raw, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "codex", "binaryOverride": override, "discoverModels": false, "probeVersion": true})
		response, err := b.Handle(context.Background(), transport.Request{Command: raw}, "")
		if err != nil {
			t.Fatal(err)
		}
		var result struct {
			Payload struct {
				Version *string         `json:"version"`
				Probe   providers.Probe `json:"probe"`
			} `json:"payload"`
		}
		if json.Unmarshal(response, &result) != nil || result.Payload.Version == nil || *result.Payload.Version != "7.8" || result.Payload.Probe.Path == nil || *result.Payload.Probe.Path != filepath.Join(shellDir, "codex") {
			t.Fatal("shell path or child environment was not used")
		}
	}
	writeShell(`exit 1`)
	owner.mu.Lock()
	owner.refreshed = time.Time{}
	owner.mu.Unlock()
	values, err := owner.Snapshot(context.Background())
	if err != nil || len(values) != 2 || values[1] != "FIXTURE_PROVIDER_VALUE=7.8" {
		t.Fatal("failed refresh discarded the prior shell snapshot")
	}
}

func TestProviderShellCancellationCleansDescendants(t *testing.T) {
	root := t.TempDir()
	t.Setenv("TMPDIR", root)
	shell := filepath.Join(root, "shell")
	marker := filepath.Join(root, "descendant")
	t.Setenv("FIXTURE_SHELL_MARKER", marker)
	if err := os.WriteFile(shell, []byte("#!/bin/sh\n(sleep 1; printf leaked > \"$FIXTURE_SHELL_MARKER\") & wait\n"), 0700); err != nil {
		t.Fatal(err)
	}
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if _, err := owner.Snapshot(ctx); err == nil {
		t.Fatal("cancelled capture succeeded")
	}
	time.Sleep(1200 * time.Millisecond)
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("shell descendant survived cancellation")
	}
	if files, _ := filepath.Glob(filepath.Join(root, ".goddard-shell-*")); len(files) != 0 {
		t.Fatal("cancelled shell capture left a temporary file")
	}
}

func TestProviderShellFallsBackAndRejectsOversizedCapture(t *testing.T) {
	root := t.TempDir()
	t.Setenv("TMPDIR", root)
	shell := filepath.Join(root, "shell")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(shell, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`if [ "$1" = -i ]; then exit 1; fi; printf 'PATH=/fallback\000' > "$GODDARD_SHELL_ENV_CAPTURE_FILE"`)
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	values, err := owner.Snapshot(context.Background())
	if err != nil || len(values) != 1 || values[0] != "PATH=/fallback" {
		t.Fatal("non-interactive fallback failed")
	}
	marker := filepath.Join(root, "oversized-writer-finished")
	t.Setenv("FIXTURE_OVERSIZE_MARKER", marker)
	write(`head -c 104857600 /dev/zero > "$GODDARD_SHELL_ENV_CAPTURE_FILE"; printf done > "$FIXTURE_OVERSIZE_MARKER"`)
	owner.mu.Lock()
	owner.values, owner.refreshed = nil, time.Time{}
	owner.mu.Unlock()
	if _, err := owner.Snapshot(context.Background()); err == nil {
		t.Fatal("oversized shell capture was accepted")
	}
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("oversized shell writer completed instead of being stopped")
	}
	if files, _ := filepath.Glob(filepath.Join(root, ".goddard-shell-*")); len(files) != 0 {
		t.Fatal("shell capture left temporary files")
	}
}

func TestProviderShellCaptureHandlesChunkedWrites(t *testing.T) {
	root := t.TempDir()
	shell := filepath.Join(root, "shell")
	if err := os.WriteFile(shell, []byte("#!/bin/sh\n{ printf 'PATH='; sleep 0.05; printf '/chunked\\000'; } > \"$GODDARD_SHELL_ENV_CAPTURE_FILE\"\n"), 0700); err != nil {
		t.Fatal(err)
	}
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	values, err := owner.Snapshot(context.Background())
	if err != nil || len(values) != 1 || values[0] != "PATH=/chunked" {
		t.Fatal("shell capture lost data across writes")
	}
}

func TestProviderShellCommandLookupIsCachedAndInvalidated(t *testing.T) {
	root := t.TempDir()
	shell := filepath.Join(root, "shell")
	first, second := filepath.Join(root, "first"), filepath.Join(root, "second")
	for _, path := range []string{first, second} {
		if err := os.WriteFile(path, []byte("#!/bin/sh\nprintf '4.2\\n'\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	count := filepath.Join(root, "lookups")
	search := "/nonexistent"
	env := providers.SearchEnvironment{InheritedPath: &search, Home: root}
	provider, command := "antigravity", "agy"
	for _, candidate := range [][2]string{{"antigravity", "agy"}, {"deepSeek", "dsh"}, {"ohMyPi", "omp"}, {"fx", "fx"}, {"muse", "muse"}, {"pi", "pi"}, {"devin", "devin"}, {"droid", "droid"}, {"grok", "grok"}} {
		if _, found := env.FindExecutable(candidate[1]); !found {
			provider, command = candidate[0], candidate[1]
			break
		}
	}
	t.Setenv("FIXTURE_LOOKUP_COUNT", count)
	t.Setenv("FIXTURE_LOOKUP_PATH", first)
	t.Setenv("FIXTURE_LOOKUP_NAME", command)
	if err := os.WriteFile(shell, []byte(`#!/bin/sh
case "$*" in
  *"command -v"*) printf x >> "$FIXTURE_LOOKUP_COUNT"; printf '%s\000%s\000claude\000alias claude=bad\000' "$FIXTURE_LOOKUP_NAME" "$FIXTURE_LOOKUP_PATH" > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
  *) printf 'PATH=/nonexistent\000FIXTURE_FLAG=ok\000' > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
esac
`), 0700); err != nil {
		t.Fatal(err)
	}
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, err := owner.snapshot(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if path, ok, err := owner.lookupCommand(context.Background(), snapshot.generation, command); err != nil || !ok || path != first {
		t.Fatal("interactive lookup did not resolve the executable")
	}
	if _, ok, err := owner.lookupCommand(context.Background(), snapshot.generation, "claude"); err != nil || ok {
		t.Fatal("shell alias was accepted as an executable")
	}
	if data, err := os.ReadFile(count); err != nil || string(data) != "x" {
		t.Fatal("provider cohort was not cached")
	}
	t.Setenv("FIXTURE_LOOKUP_PATH", second)
	owner.mu.Lock()
	owner.refreshed = time.Time{}
	owner.mu.Unlock()
	newSnapshot, err := owner.snapshot(context.Background())
	if err != nil || newSnapshot.generation == snapshot.generation {
		t.Fatal("shell refresh did not advance generation")
	}
	if _, _, err := owner.lookupCommand(context.Background(), snapshot.generation, command); err == nil {
		t.Fatal("stale lookup generation was accepted")
	}
	if path, ok, err := owner.lookupCommand(context.Background(), newSnapshot.generation, command); err != nil || !ok || path != second {
		t.Fatal("shell refresh did not invalidate lookup cache")
	}
	if data, err := os.ReadFile(count); err != nil || string(data) != "xx" {
		t.Fatal("lookup was not refreshed exactly once")
	}
	t.Run("default provider", func(t *testing.T) {
		if _, found := env.FindExecutable(command); found {
			t.Skip("all candidate commands exist in standard directories")
		}
		b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{Environment: env}, Shell: owner}
		raw, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": provider, "binaryOverride": nil, "discoverModels": false, "probeVersion": true})
		response, err := b.Handle(context.Background(), transport.Request{Command: raw}, "")
		if err != nil {
			t.Fatal(err)
		}
		var result struct {
			Payload struct {
				Version *string         `json:"version"`
				Probe   providers.Probe `json:"probe"`
			} `json:"payload"`
		}
		if json.Unmarshal(response, &result) != nil || result.Payload.Version == nil || *result.Payload.Version != "4.2" || result.Payload.Probe.Path == nil || *result.Payload.Probe.Path != second {
			t.Fatal("default provider probe did not use interactive shell lookup")
		}
	})
}

func TestProviderShellRefreshFencesInFlightLookup(t *testing.T) {
	root := t.TempDir()
	shell := filepath.Join(root, "shell")
	program := filepath.Join(root, "provider")
	started, release := filepath.Join(root, "started"), filepath.Join(root, "release")
	for _, pair := range [][2]string{{"FIXTURE_LOOKUP_STARTED", started}, {"FIXTURE_LOOKUP_RELEASE", release}, {"FIXTURE_LOOKUP_PROGRAM", program}} {
		t.Setenv(pair[0], pair[1])
	}
	if err := os.WriteFile(program, []byte("#!/bin/sh\nexit 0\n"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(shell, []byte(`#!/bin/sh
case "$*" in
  *"command -v"*) printf x > "$FIXTURE_LOOKUP_STARTED"; while [ ! -f "$FIXTURE_LOOKUP_RELEASE" ]; do sleep 0.01; done; printf 'agy\000%s\000' "$FIXTURE_LOOKUP_PROGRAM" > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
  *) printf 'PATH=/nonexistent\000' > "$GODDARD_SHELL_ENV_CAPTURE_FILE" ;;
esac
`), 0700); err != nil {
		t.Fatal(err)
	}
	defer os.WriteFile(release, []byte("release"), 0600)
	owner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	old, err := owner.snapshot(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, _, err := owner.lookupCommand(context.Background(), old.generation, "agy"); done <- err }()
	deadline := time.Now().Add(2 * time.Second)
	for {
		if _, err := os.Stat(started); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("interactive lookup did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	owner.mu.Lock()
	owner.refreshed = time.Time{}
	owner.mu.Unlock()
	current, err := owner.snapshot(context.Background())
	if err != nil || current.generation == old.generation {
		t.Fatal("refresh did not advance generation")
	}
	if err := os.WriteFile(release, []byte("release"), 0600); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-done:
		if err == nil {
			t.Fatal("stale in-flight lookup was accepted")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("in-flight lookup did not finish")
	}
	if path, ok, err := owner.lookupCommand(context.Background(), current.generation, "agy"); err != nil || !ok || path != program {
		t.Fatal("fresh generation could not resolve the command")
	}
}
