package integrations

import (
	"context"
	"testing"
)

func TestSettingsResolverUsesLatestSettingsAndCatalogPrecedence(t *testing.T) {
	current := []byte(`{"integrations":[{"id":"shared","variantId":"v","auth":"needsAuth"}],"mcp_servers":[{"id":"shared","transport":"http","url":"https://example.invalid"},{"id":"remote","transport":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"synthetic"}},{"id":"local","transport":"stdio","command":"fixture"}]}`)
	resolve := SettingsResolver(func() []byte { return current }, nil)
	if _, err := resolve(context.Background(), "shared"); err == nil {
		t.Fatal("missing catalog fell back to a user server")
	}
	remote, err := resolve(context.Background(), "remote")
	if err != nil || remote == nil || remote.URL != "https://example.invalid/mcp" || remote.Headers.Get("Authorization") != "synthetic" {
		t.Fatal("remote settings were not resolved")
	}
	local, err := resolve(context.Background(), "local")
	if err != nil || local != nil {
		t.Fatal("stdio server exposed as HTTP")
	}
	current = []byte(`{"mcp_servers":[]}`)
	remote, err = resolve(context.Background(), "remote")
	if err != nil || remote != nil {
		t.Fatal("resolver retained stale settings")
	}
}

func TestStableRuntimeLaunchFencesEnabledProviderIntegrations(t *testing.T) {
	for _, tc := range []struct {
		document, provider string
		blocked            bool
	}{
		{`{"integrations_enabled":true,"integrations":[{"id":"x","variantId":"v","providers":["codex"]}]}`, "codex", true},
		{`{"integrations_enabled":true,"mcp_servers":[{"id":"x","transport":"stdio","command":"fixture","providers":["devin"]}]}`, "devin", true},
		{`{"integrations_enabled":true,"mcp_servers":[{"id":"x","transport":"http","url":"https://example.invalid","providers":["claude"]}]}`, "codex", false},
		{`{"integrations_enabled":false,"mcp_servers":[{"id":"x","transport":"stdio","command":"fixture","providers":["codex"]}]}`, "codex", false},
		{`invalid`, "codex", true},
	} {
		err := ValidateStableRuntimeLaunch([]byte(tc.document), tc.provider)
		if (err != nil) != tc.blocked {
			t.Fatal("unexpected runtime integration gate")
		}
	}
}
