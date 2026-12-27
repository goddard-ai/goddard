package backend

import (
	"context"
	"encoding/json"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestWorkspaceSlashCommandsMatchRust(t *testing.T) {
	home, root := t.TempDir(), t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("CLAUDE_CONFIG_DIR", filepath.Join(home, "custom"))
	t.Setenv("XDG_CONFIG_HOME", filepath.Join(home, ".config"))
	write := func(base, path, data string) {
		t.Helper()
		path = filepath.Join(base, path)
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(data), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(root, ".goddard/commands/plan.md", "---\ndescription: >\n  project\n  wins\nargument-hint: [foo, bar]\n---\nPlan $ARGUMENTS")
	write(home, ".config/goddard/commands/plan.md", "user loses")
	write(root, ".waku/commands/nested/test.md", "# heading\n\n"+strings.Repeat("ü", 101))
	write(root, ".goddard/commands/land.md", "reserved")
	write(root, ".goddard/commands/compact.md", "provider dependent")
	write(root, ".goddard/commands/.hidden.md", "hidden")
	write(root, ".goddard/commands/large.md", strings.Repeat("a", 65537))
	write(root, ".agents/skills/demo/SKILL.md", "---\nname: demo\ndescription: Skill\n---\nbody")
	write(root, ".claude/commands/native.md", "native")
	write(home, "custom/commands/user.md", "custom")
	write(home, ".codex/prompts/check.md", "codex prompt")
	write(root, ".opencode/command/open.md", "open")
	write(root, ".cursor/commands/edit.md", "edit")
	write(root, "plugin/.codex-plugin/plugin.json", `{"name":"example"}`)
	write(root, "plugin/skills/run/SKILL.md", "---\nname: hello\n---\n")
	if err := os.MkdirAll(filepath.Join(root, ".codex/skills"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(root, "plugin/skills/run"), filepath.Join(root, ".codex/skills/run")); err != nil {
		t.Fatal(err)
	}
	scripts := map[string]string{
		"claude": `read -r line
echo '{"type":"control_response","response":{"request_id":"waku-initialize-catalog","response":{"commands":[{"name":"/remote","argumentHint":" arg "},{"name":"plan"}]}}}'`,
		"amp": `echo '{"skills":[{"name":"remote","description":" amp "},{"name":"bad name"}]}'`,
		"pi": `read -r line
echo '{"id":"waku-command-catalog","success":true,"data":{"commands":[{"name":"skill:remote","source":"skill"},{"name":"more","source":"prompt","sourceInfo":{"scope":"project"},"input":{"hint":"pi"}}]}}'`,
		"ohMyPi": `echo '{"type":"available_commands_update","commands":[{"name":"remote","input":{"hint":"omp"}}]}'`,
		"codex": `read -r line
echo '{"id":0,"result":{}}'
read -r line
read -r line
read -r line
echo '{"id":2,"result":{"data":[{"skills":[{"name":"remote","interface":{"shortDescription":"test"}},{"name":"off","enabled":false}]}]}}'
echo '{"id":1,"result":{"data":[{"name":"goals","enabled":true},{"name":"fast_mode","enabled":true}]}}'`,
	}
	backend := &WorkspaceFileBackend{CommandProbe: &FixtureProviderProbeBackend{Config: providers.FastProbeConfig{Environment: providers.CurrentSearchEnvironment(), Translate: func(s string) string { return s }}}}
	goClient, rustClient := worktreeOracleClientsIn(t, backend, home)
	for i, provider := range []string{"codex", "claude", "amp", "pi", "ohMyPi", "openCode", "openCode2", "cursor", "copilot", "devin", "fx", "deepSeek", "droid", "goose", "grok", "kimi", "muse", "antigravity"} {
		binary := filepath.Join(home, provider)
		if script, ok := scripts[provider]; ok {
			write(home, provider, "#!/bin/sh\n"+script+"\n")
		}
		op := map[string]any{"type": "discoverSlashCommands", "provider": provider, "project_root": root, "binary_override": binary}
		raw, _ := json.Marshal(map[string]any{"type": "workspace", "operation": op})
		if _, err := backend.Handle(t.Context(), transport.Request{Command: raw}, "agent"); err == nil {
			t.Fatal("accepted agent")
		}
		got := worktreeRequest(t, goClient, 2000+i, op)
		want := worktreeRequest(t, rustClient, 2000+i, op)
		if got["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatalf("%s Go %v Rust %v", provider, got, want)
		}
		if _, ok := scripts[provider]; ok {
			data, _ := json.Marshal(got)
			if !strings.Contains(string(data), `"name":"remote"`) {
				t.Fatal(provider, "missing provider output")
			}
		}
	}
}

func TestOpenCodeSlashReadiness(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	calls := 0
	client := &openCodeClient{request: func(method, path string, body []byte, limit int64) ([]byte, bool) {
		u, err := url.Parse(path)
		if err != nil || u.Query().Get("location[directory]") != "/tmp/project name" || method != "GET" {
			t.Fatal(method, path)
		}
		if u.Path == "/api/plugin" {
			calls++
			if calls == 1 {
				return []byte(`{"data":[]}`), true
			}
			return []byte(`{"data":[{"id":"command","state":{"status":"active"}},{"id":"config-command","state":{"status":"failed"}},{"id":"opencode.config.skill","state":{"status":"active"}}]}`), true
		}
		if calls == 1 {
			return []byte(`{"data":[{"name":"early"}]}`), true
		}
		return []byte(`{"data":[{"name":"ready"}]}`), true
	}}
	if got := openCodeSlashCommands(ctx, client, "/tmp/project name"); len(got) != 1 || got[0].Name != "ready" || calls != 2 {
		t.Fatal(got, calls)
	}
}
