package integrations

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

func TestFileDeliveryRefreshAndRemoval(t *testing.T) {
	home := t.TempDir()
	current := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","headers":{"Authorization":"upstream-only"},"providers":["claude","copilot","amp","antigravity","ohMyPi","muse"]}]}`)
	d := &FileDelivery{Home: home, Read: func() ([]byte, error) { return current, nil }, Address: "127.0.0.1:12345", Token: "fixture"}
	empty := []byte(`{}`)
	if err := d.Validate(empty, current, false); err != nil {
		t.Fatal(err)
	}
	if err := d.Validate(current, empty, false); err != nil {
		t.Fatal(err)
	}
	if err := d.Validate(empty, bytes.ReplaceAll(current, []byte("claude"), []byte("cursor")), false); err == nil {
		t.Fatal("accepted unsupported ACP changes")
	}
	path, _, _ := ProviderJSONTarget(home, "claude")
	if err := os.WriteFile(path, []byte(`{"keep":true,"mcpServers":{"personal":{"command":"local"},"goddard_old":{"command":"obsolete"}}}`), 0600); err != nil {
		t.Fatal(err)
	}
	failed := func(provider string) { t.Errorf("sync failed for %s", provider) }
	d.Refresh(failed)
	for _, provider := range fileProviders {
		target, _, _ := ProviderJSONTarget(home, provider)
		data, err := os.ReadFile(target)
		if err != nil || !bytes.Contains(data, []byte("goddard_remote")) || bytes.Contains(data, []byte("upstream-only")) || bytes.Contains(data, []byte("goddard_old")) || !bytes.Contains(data, []byte("127.0.0.1:12345/mcp/remote")) {
			t.Fatalf("incorrect provider config for %s", provider)
		}
		if err := d.Prepare(provider, true); err == nil {
			t.Fatal("managed session inherited global integrations")
		}
	}
	before, _ := os.Stat(path)
	d.Refresh(failed)
	after, _ := os.Stat(path)
	if !os.SameFile(before, after) {
		t.Fatal("unchanged config rewritten")
	}
	current = []byte(`null`)
	if err := d.Prepare("claude", false); err == nil {
		t.Fatal("accepted malformed settings")
	}
	current = empty
	d.Refresh(failed)
	data, err := os.ReadFile(path)
	if err != nil || bytes.Contains(data, []byte("goddard_")) || !bytes.Contains(data, []byte("personal")) || !bytes.Contains(data, []byte("keep")) {
		t.Fatal("provider cleanup did not preserve personal settings")
	}
}

func TestFileDeliveryDoesNotFollowLinks(t *testing.T) {
	home := t.TempDir()
	target := t.TempDir()
	if err := os.Symlink(target, filepath.Join(home, ".copilot")); err != nil {
		t.Fatal(err)
	}
	d := &FileDelivery{Home: home, Address: "127.0.0.1:12345", Token: "fixture", Read: func() ([]byte, error) {
		return []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"x","transport":"stdio","command":"local","providers":["copilot","claude"]}]}`), nil
	}}
	var failures []string
	d.Refresh(func(provider string) { failures = append(failures, provider) })
	if len(failures) != 1 || failures[0] != "copilot" {
		t.Fatalf("unexpected sync failures %v", failures)
	}
	if _, err := os.Stat(filepath.Join(target, "mcp-config.json")); !os.IsNotExist(err) {
		t.Fatal("followed link")
	}
	if _, err := os.Stat(filepath.Join(home, ".claude.json")); err != nil {
		t.Fatal(err)
	}
}

func TestACPStdioAssignmentsRequireNegotiatedSupport(t *testing.T) {
	empty := []byte(`{}`)
	local := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"local","transport":"stdio","command":"/fixture/mcp","providers":["cursor","grok","kimi","devin","fx","droid","copilot"]}]}`)
	d := &FileDelivery{Address: "127.0.0.1:12345", Token: "fixture"}
	if d.Validate(empty, local, false) == nil {
		t.Fatal("unsupported host accepted stdio assignments")
	}
	d.ACPStdio = true
	if err := d.Validate(empty, local, false); err != nil {
		t.Fatal(err)
	}
	for _, provider := range acpProviders {
		launch, err := StableRuntimeMCPServers(local, provider, d.SupportsStdio(provider), d.Address, d.Token)
		if err != nil || len(launch.Stdio) != 1 || len(launch.HTTP) != 0 || launch.ProxyToken != "" {
			t.Fatalf("invalid launch for %s", provider)
		}
	}
	http := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","providers":["cursor"]}]}`)
	if d.Validate(empty, http, false) == nil || d.Validate(http, empty, false) == nil {
		t.Fatal("stdio capability allowed changing HTTP delivery")
	}
}

func TestACPHTTPFallbackTracksRestartsAndDowngrades(t *testing.T) {
	home := t.TempDir()
	cache := filepath.Join(t.TempDir(), "integration-http-capable-providers.json")
	current := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","headers":{"Authorization":"upstream-only"},"providers":["cursor"]}]}`)
	d := &FileDelivery{Home: home, Address: "127.0.0.1:12345", Token: "fixture", Read: func() ([]byte, error) { return current, nil }, ACPStdio: true, HTTP: OpenCapabilities(cache)}
	if err := d.Validate([]byte(`{}`), current, false); err != nil {
		t.Fatal(err)
	}
	if _, err := d.LaunchACP("cursor", true); err == nil {
		t.Fatal("global server exposed to managed session")
	}
	path, _, _ := ProviderJSONTarget(home, "cursor")
	check := func(wantFile bool) {
		t.Helper()
		launch, err := d.LaunchACP("cursor", false)
		if err != nil || launch.HTTP["remote"] != "http://127.0.0.1:12345/mcp/remote" || launch.ProxyToken != "fixture" {
			t.Fatal("invalid HTTP launch")
		}
		data, err := os.ReadFile(path)
		if err != nil || bytes.Contains(data, []byte("goddard_remote")) != wantFile || bytes.Contains(data, []byte("upstream-only")) {
			t.Fatal("unexpected HTTP fallback")
		}
	}
	check(true)
	if err := d.RecordHTTP("cursor", true); err != nil {
		t.Fatal(err)
	}
	d.HTTP = OpenCapabilities(cache)
	check(false)
	if err := d.RecordHTTP("cursor", false); err != nil {
		t.Fatal(err)
	}
	d.HTTP = OpenCapabilities(cache)
	check(true)
}

func TestMCPBridgeTransportSelection(t *testing.T) {
	current := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","providers":["openCode2","deepSeek"]},{"id":"local","transport":"stdio","command":"/fixture/mcp","providers":["deepSeek"]}]}`)
	d := &FileDelivery{Read: func() ([]byte, error) { return current, nil }, Address: "127.0.0.1:12345", Token: "fixture"}
	if d.Validate([]byte(`{}`), current, false) == nil {
		t.Fatal("legacy host accepted bridge assignments")
	}
	d.Bridge = true
	if err := d.Validate([]byte(`{}`), current, false); err != nil {
		t.Fatal(err)
	}
	for _, provider := range []string{"openCode", "deepSeek"} {
		m, err := d.LaunchBridge(provider)
		if err != nil || len(m.HTTP) != 1 || (len(m.Stdio) > 0) != (provider == "deepSeek") {
			t.Fatalf("unexpected delivery for %s: %v", provider, err)
		}
	}
	unsupported := bytes.ReplaceAll(current, []byte("deepSeek"), []byte("openCode"))
	if d.Validate(current, unsupported, false) == nil {
		t.Fatal("OpenCode accepted a stdio server")
	}
}

func TestGooseMCPIsSessionOnly(t *testing.T) {
	raw := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","providers":["goose"]},{"id":"probe","transport":"stdio","command":"probe","providers":["goose"]}]}`)
	d := &FileDelivery{ACPStdio: true, HTTP: OpenCapabilities(filepath.Join(t.TempDir(), "caps")), Address: "127.0.0.1:12345", Token: "fixture", Read: func() ([]byte, error) { return raw, nil }}
	if d.Validate([]byte(`{}`), raw, false) == nil {
		t.Fatal("accepted Goose on legacy host")
	}
	d.Goose = true
	if err := d.Validate([]byte(`{}`), raw, false); err != nil {
		t.Fatal(err)
	}
	servers, err := d.LaunchACP("goose", false)
	if err != nil || len(servers.HTTP) != 1 || len(servers.Stdio) != 1 || d.Handles("goose") {
		t.Fatal("invalid Goose MCP delivery")
	}
}
