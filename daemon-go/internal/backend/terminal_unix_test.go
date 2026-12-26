//go:build darwin || linux

package backend

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestTerminalCommandFraming(t *testing.T) {
	path := "/tmp/it's/script"
	tests := []struct {
		name, shell, suffix, want string
		closeOnSuccess            bool
	}{
		{"nushell interactive", "/usr/bin/nu", ".nu", `open --raw "/tmp/it's/script"; source "/tmp/it's/script"; print --no-newline $"(char esc)]2;goddard-command-exit:($env.LAST_EXIT_CODE)(char esc)\\"`, false},
		{"nushell close", "/usr/bin/nu", ".nu", `open --raw "/tmp/it's/script"; source "/tmp/it's/script"; let term_status = $env.LAST_EXIT_CODE; print --no-newline $"(char esc)]2;goddard-command-exit:($term_status)(char esc)\\"; if $term_status == 0 { exit }`, true},
		{"powershell interactive", "/usr/bin/pwsh", ".ps1", `Get-Content -LiteralPath '/tmp/it''s/script'; . '/tmp/it''s/script'; [Console]::Write("$([char]27)]2;goddard-command-exit:$([int](-not $?))$([char]27)\")`, false},
		{"powershell close", "/usr/bin/pwsh", ".ps1", `Get-Content -LiteralPath '/tmp/it''s/script'; . '/tmp/it''s/script'; $term_ok = $?; [Console]::Write("$([char]27)]2;goddard-command-exit:$([int](-not $term_ok))$([char]27)\"); if ($term_ok) { exit }`, true},
		{"fish", "/usr/bin/fish", "", `cat '/tmp/it\'s/script'; source '/tmp/it\'s/script'; printf '\033]2;goddard-command-exit:%s\033\\' $status`, false},
		{"posix", "/bin/sh", "", `cat '/tmp/it'\''s/script'; . '/tmp/it'\''s/script'; printf '\033]2;goddard-command-exit:%s\033\\' "$?"`, false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if got := terminalSourceLine(tc.shell, path, tc.closeOnSuccess); got != tc.want {
				t.Fatalf("source line = %q, want %q", got, tc.want)
			}
			b := &TerminalBackend{Scripts: t.TempDir()}
			const script = "fixture text"
			file, line, err := b.commandScript(tc.shell, &storage.CustomCommandSetting{Script: script, CloseOnSuccess: tc.closeOnSuccess})
			if err != nil {
				t.Fatal(err)
			}
			raw, err := os.ReadFile(file)
			if err != nil || string(raw) != script || filepath.Ext(file) != tc.suffix || !strings.Contains(line, file) {
				t.Fatalf("materialized script = %q, line = %q, content = %q, err = %v", file, line, raw, err)
			}
		})
	}
}
