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
