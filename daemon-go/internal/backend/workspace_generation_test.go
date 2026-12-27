package backend

import (
	"bytes"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestWorkspaceGenerateMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	repo, bin := t.TempDir(), t.TempDir()
	worktreeTestGit(t, repo, "init", "-b", "main")
	write := func(name, text string) {
		t.Helper()
		if err := os.WriteFile(name, []byte(text), 0700); err != nil {
			t.Fatal(err)
		}
	}
	binary := filepath.Join(bin, "provider")
	write(binary, `#!/bin/sh
set -eu
if [ "$1 $2" = "exec --help" ]; then echo --no-session-log; exit 0; fi
test "$NO_COLOR" = 1 && test "$CI" = 1 || exit 4
dir=$(dirname "$0")
for arg in "$@"; do
  if [ -n "$arg" ] && [ -f "$arg" ]; then
    cat "$arg"
    echo "$arg" > "$dir/settings"
  else
    printf '%s\0' "$arg"
  fi
done > "$dir/log"
if [ -f "$dir/fail" ]; then echo "fixture failed" >&2; exit 1; fi
cat "$dir/output"
`)
	goClient, rustClient := worktreeOracleClients(t)
	id := 900
	check := func(provider string, op map[string]any, output string, success bool) {
		t.Helper()
		id++
		op["cwd"] = repo
		op["invocation"] = map[string]any{"provider": provider, "binary": binary, "model": "custom", "reasoning_effort": "high"}
		write(filepath.Join(bin, "output"), output)
		log := filepath.Join(bin, "log")
		write(log, "")
		want := worktreeRequest(t, rustClient, id, op)
		args, err := os.ReadFile(log)
		if err != nil || (want["status"] == "ok") != success || (success && len(args) == 0) {
			t.Fatalf("Rust %s %v: %v %v", provider, op["type"], want, err)
		}
		write(log, "")
		got := worktreeRequest(t, goClient, id, op)
		actual, err := os.ReadFile(log)
		if err != nil || !reflect.DeepEqual(got, want) || !bytes.Equal(actual, args) {
			t.Fatalf("%s %v: got %v %.280q (%d), want %v %.280q (%d), %v", provider, op["type"], got, actual, len(actual), want, args, len(args), err)
		}
		if provider == "amp" {
			path, err := os.ReadFile(filepath.Join(bin, "settings"))
			if err != nil {
				t.Fatal(err)
			}
			if _, err := os.Stat(strings.TrimSpace(string(path))); !os.IsNotExist(err) {
				t.Fatal("Amp settings left behind")
			}
		}
	}
	title := map[string]any{"type": "generateSessionTitle", "current_title": "Workspace", "user_request": "Example", "completion": "Done"}
	for _, provider := range []string{"antigravity", "amp", "claude", "codex", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "goose", "grok", "kimi", "muse", "ohMyPi", "pi"} {
		check(provider, title, "\"Title.\"\n", true)
	}
	check("claude", title, "one\ntwo", false)
	title["user_request"] = strings.Repeat("é", 30001)
	check("codex", title, "Example", true)
	commit := map[string]any{"type": "generateCommitMessage", "include_unstaged": false}
	check("codex", commit, "", false)
	write(filepath.Join(repo, "file"), "staged\n")
	worktreeTestGit(t, repo, "add", "file")
	write(filepath.Join(repo, "file"), "modified\n")
	check("codex", commit, "Commit subject: Stage example.", true)
	commit["include_unstaged"] = true
	check("claude", commit, "Example", true)
	terminal := map[string]any{"type": "generateTerminalCommand", "request": " list files ", "scrollback": strings.Repeat("界", 5000) + "!", "shell": " zsh "}
	check("claude", terminal, "\x60\x60\x60sh\nCommand: $ \x60ls -l\x60\n\x60\x60\x60", true)
	check("codex", terminal, "first  \n second\n", true)
	check("codex", terminal, "", false)
	write(filepath.Join(repo, "file"), strings.Repeat("é", 52000))
	check("codex", commit, "Example", true)
	write(filepath.Join(bin, "fail"), "")
	check("codex", terminal, "", false)
}

func TestWorkspaceGenerateLimits(t *testing.T) {
	var output = generationOutput{limit: 5}
	for _, part := range []string{"12", "3456", "78"} {
		if n, err := output.Write([]byte(part)); n != len(part) || err != nil {
			t.Fatal(n, err)
		}
	}
	if got := output.text(); got != "12345\n[diagnostic output truncated]\n" {
		t.Fatal(got)
	}
	if got := normalizeGeneratedCommand("command: $ 'echo hi'"); got != "echo hi" {
		t.Fatal(got)
	}
	if got := normalizeGeneratedCommand(strings.Repeat("界", 4001)); got != strings.Repeat("界", 4000) {
		t.Fatal("command was not capped by character count")
	}
}
