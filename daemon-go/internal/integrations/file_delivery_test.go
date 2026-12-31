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
