package integrations

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestProviderEntriesRespectGatesAndCollision(t *testing.T) {
	snapshot := []byte(`{"integrations_enabled":true,"integrations":[{"id":"shared","variantId":"v","providers":["claude","cursor"],"auth":"connected"}],"mcp_servers":[{"id":"shared","transport":"stdio","command":"synthetic-command","providers":["claude","cursor"]},{"id":"remote","transport":"http","url":"https://example.invalid","headers":{"Authorization":"synthetic-upstream"},"providers":["claude","cursor"]}]}`)
	claude, err := ProviderFileEntries(snapshot, "claude", "127.0.0.1:1234", "synthetic-proxy", false)
	if err != nil {
		t.Fatal(err)
	}
	var shared map[string]any
	if json.Unmarshal(claude["goddard_shared"], &shared) != nil || shared["command"] != "synthetic-command" {
		t.Fatal("user server did not replace catalog entry")
	}
	if strings.Contains(string(claude["goddard_remote"]), "synthetic-upstream") {
		t.Fatal("upstream credential leaked to provider")
	}
	cursor, err := ProviderFileEntries(snapshot, "cursor", "127.0.0.1:1234", "synthetic-proxy", false)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(cursor["goddard_shared"]), "synthetic-command") || cursor["goddard_remote"] == nil {
		t.Fatal("ACP stdio delivery was duplicated")
	}
	capable, err := ProviderFileEntries(snapshot, "claude", "127.0.0.1:1234", "synthetic-proxy", true)
	if err != nil || len(capable) != 0 {
		t.Fatal("HTTP-capable provider received file entries")
	}
	disabled, err := ProviderFileEntries([]byte(`{"integrations_enabled":false}`), "claude", "", "", false)
	if err != nil || len(disabled) != 0 {
		t.Fatal("disabled integration received entries")
	}
	if _, _, ok := ProviderJSONTarget(t.TempDir(), "grok"); ok {
		t.Fatal("TOML provider claimed JSON target")
	}
}

func TestProviderFileEntriesForUserServers(t *testing.T) {
	snapshot := []byte(`{"integrations_enabled":true,"mcp_servers":[
 {"id":"notes","transport":"stdio","command":"/bin/custom","args":["--serve"],"env":{"TOKEN":"v"},"providers":["claude","cursor"]},
 {"id":"remote","transport":"http","url":"https://mcp.example.com/mcp","headers":{},"providers":["claude","cursor"]}]}`)
	for _, provider := range []string{"claude", "cursor", "amp"} {
		t.Run(provider, func(t *testing.T) {
			entries, err := ProviderFileEntries(snapshot, provider, "127.0.0.1:9999", "fixture", false)
			if err != nil {
				t.Fatal(err)
			}
			if provider == "amp" {
				if len(entries) != 0 {
					t.Fatal("unselected provider received servers")
				}
				return
			}
			var remote struct {
				URL     string
				Headers map[string]string
			}
			if json.Unmarshal(entries["goddard_remote"], &remote) != nil || remote.URL != "http://127.0.0.1:9999/mcp/remote" || remote.Headers["Authorization"] != "Bearer fixture" {
				t.Fatal("wrong proxy URL or authorization")
			}
			if provider == "cursor" {
				if len(entries) != 1 {
					t.Fatal("ACP file should only contain the remote server")
				}
				return
			}
			var notes struct {
				Command string
				Args    []string
				Env     map[string]string
			}
			if len(entries) != 2 || json.Unmarshal(entries["goddard_notes"], &notes) != nil || notes.Command != "/bin/custom" || len(notes.Args) != 1 || notes.Args[0] != "--serve" || notes.Env["TOKEN"] != "v" {
				t.Fatal("stdio server did not retain its launch settings")
			}
		})
	}
}
