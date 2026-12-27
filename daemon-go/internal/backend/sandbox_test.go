package backend

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestSandboxAuthStatusAgainstRust(t *testing.T) {
	root := t.TempDir()
	goClient, rustClient := worktreeOracleClientsIn(t, &FixtureProviderProbeBackend{DataDir: root}, root)
	request := nativeRequester(t)
	id := 6050
	check := func(provider string, signedIn bool) {
		t.Helper()
		id++
		cmd := map[string]any{"type": "sandboxAuthStatus", "provider": provider}
		got, want := request(goClient, id, cmd), request(rustClient, id, cmd)
		if !reflect.DeepEqual(got, want) || got["signedIn"] != signedIn {
			t.Fatalf("%s Go %v Rust %v", provider, got, want)
		}
	}
	for _, entry := range []struct{ provider, path string }{
		{"devin", "devin/.local/share/devin/credentials.toml"},
		{"codex", "codex/.codex/auth.json"},
		{"amp", "amp/.config/amp/fixture"},
		{"ohMyPi", "ohmypi/.omp/fixture"},
	} {
		check(entry.provider, false)
		path := filepath.Join(root, "sandbox-homes", entry.path)
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
		check(entry.provider, false)
		if err := os.WriteFile(path, nil, 0600); err != nil {
			t.Fatal(err)
		}
		check(entry.provider, true)
	}
	check("openCode", false)
}

func fakeShuru(t *testing.T, root, script string) string {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("shell fixture")
	}
	path := filepath.Join(root, "fake-shuru")
	if err := os.WriteFile(path, []byte("#!/bin/sh\nset -eu\n"+script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("GODDARD_SHURU_BIN", path)
	return path
}

func TestSandboxSignInAgainstRust(t *testing.T) {
	root := t.TempDir()
	fakeShuru(t, root, `printf '%s\000' "$@" >> "$0.args"
if [ "$1" = checkpoint ] && [ "$2" = list ]; then printf 'NAME SIZE CREATED\n'; fi
`)
	goClient, rustClient := worktreeOracleClientsIn(t, &FixtureProviderProbeBackend{DataDir: root}, root)
	request := nativeRequester(t)
	log := filepath.Join(root, "fake-shuru.args")
	take := func() []byte {
		t.Helper()
		data, err := os.ReadFile(log)
		if err != nil || !bytes.Contains(data, []byte("create\x00waku-provider-")) {
			t.Fatal("missing checkpoint creation", err)
		}
		if err = os.Truncate(log, 0); err != nil {
			t.Fatal(err)
		}
		return data
	}
	for i, provider := range []string{"codex", "claude", "amp", "cursor", "devin", "droid", "fx", "goose", "grok", "kimi", "ohMyPi", "pi"} {
		cmd := map[string]any{"type": "sandboxSignIn", "provider": provider}
		got := request(goClient, 6100+i, cmd)
		actual := take()
		want := request(rustClient, 6100+i, cmd)
		expected := take()
		if !bytes.Equal(actual, expected) {
			t.Fatalf("%s checkpoint command differs from Rust", provider)
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("%s sign-in command differs from Rust: %v vs %v", provider, got, want)
		}
	}
}

func TestSandboxSignInExistingImageAndFailure(t *testing.T) {
	root := t.TempDir()
	fakeShuru(t, root, `if [ "$1" = init ]; then exit 0; fi
test "$1 $2" = 'checkpoint list'
printf 'NAME SIZE CREATED\nwaku-provider-codex 1 now\n'
`)
	b := &FixtureProviderProbeBackend{DataDir: root}
	req := transport.Request{Command: json.RawMessage(`{"type":"sandboxSignIn","provider":"codex"}`)}
	if _, err := b.Handle(t.Context(), req, "agent"); err == nil {
		t.Fatal("agent sign-in allowed")
	}
	if _, err := b.Handle(t.Context(), req, ""); err != nil {
		t.Fatal(err)
	}
	if _, err := b.sandboxSignIn(t.Context(), "claude"); err == nil || !strings.Contains(err.Error(), "failed to build") {
		t.Fatal("missing build failure", err)
	}
	if _, err := os.Stat(filepath.Join(root, "sandbox-homes", "claude")); !os.IsNotExist(err) {
		t.Fatal("created home after build failure")
	}
	fakeShuru(t, root, "exit 1\n")
	if _, err := b.Handle(t.Context(), req, ""); err == nil || !strings.Contains(err.Error(), "shuru init") {
		t.Fatal("missing init failure", err)
	}
}
