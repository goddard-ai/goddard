package integrations

import "testing"

func TestSettingsResolverUsesLatestSettingsAndCatalogPrecedence(t *testing.T) {
	current := []byte(`{"integrations":[{"id":"shared","variantId":"v","auth":"needsAuth"}],"mcp_servers":[{"id":"shared","transport":"http","url":"https://example.invalid"},{"id":"remote","transport":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"synthetic"}},{"id":"local","transport":"stdio","command":"fixture"}]}`)
	resolve := SettingsResolver(func() []byte { return current }, nil)
	if _, err := resolve("shared"); err == nil {
		t.Fatal("missing catalog fell back to a user server")
	}
	remote, err := resolve("remote")
	if err != nil || remote == nil || remote.URL != "https://example.invalid/mcp" || remote.Headers.Get("Authorization") != "synthetic" {
		t.Fatal("remote settings were not resolved")
	}
	local, err := resolve("local")
	if err != nil || local != nil {
		t.Fatal("stdio server exposed as HTTP")
	}
	current = []byte(`{"mcp_servers":[]}`)
	remote, err = resolve("remote")
	if err != nil || remote != nil {
		t.Fatal("resolver retained stale settings")
	}
}
