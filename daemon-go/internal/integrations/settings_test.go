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

func TestSettingsResolverUserEndpoints(t *testing.T) {
	resolve := SettingsResolver(func() []byte {
		return []byte(`{"integrations_enabled":true,"mcp_servers":[
 {"id":"notes","transport":"stdio","command":"/bin/custom","args":["--serve"],"env":{"TOKEN":"v"}},
 {"id":"remote","transport":"http","url":"https://mcp.example.com/mcp","headers":{"Authorization":"Bearer user-key"}}]}`)
	}, nil)
	remote, err := resolve(t.Context(), "remote")
	if err != nil || remote == nil || remote.URL != "https://mcp.example.com/mcp" || len(remote.Headers) != 1 || len(remote.Headers.Values("Authorization")) != 1 || remote.Headers.Get("Authorization") != "Bearer user-key" {
		t.Fatal("remote endpoint or headers differ")
	}
	for _, id := range []string{"notes", "missing"} {
		if upstream, err := resolve(t.Context(), id); err != nil || upstream != nil {
			t.Errorf("%s unexpectedly resolved or failed", id)
		}
	}
}

func TestTaskProxyGrantsAndRevocation(t *testing.T) {
	proxy, err := NewProxy("fixture-master", SettingsResolver(nil, nil))
	if err != nil {
		t.Fatal(err)
	}
	token, err := proxy.Scope("task", []string{"linear"}, true)
	if err != nil {
		t.Fatal(err)
	}
	if !proxy.permits(token, "linear") || proxy.permits(token, "github") || proxy.permits("unknown", "linear") || !proxy.permits("fixture-master", "github") {
		t.Fatal("incorrect endpoint permissions")
	}
	proxy.RevokeTask("task")
	if proxy.permits(token, "linear") {
		t.Fatal("revoked grant retained")
	}
	disabled, err := proxy.Scope("task", []string{"linear"}, false)
	if err != nil {
		t.Fatal(err)
	}
	if proxy.permits(disabled, "linear") {
		t.Fatal("disabled grant retained")
	}
}

func TestStableMCPUpdateRetainsOtherProviderAssignments(t *testing.T) {
	current := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"existing","transport":"stdio","command":"fixture","providers":["claude"]}]}`)
	addCodex := []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"existing","transport":"stdio","command":"fixture","providers":["claude","codex"]}]}`)
	if err := ValidateStableMCPUpdate(current, addCodex, true, "", ""); err != nil {
		t.Fatal(err)
	}
	if err := ValidateStableMCPUpdate(current, addCodex, false, "", ""); err == nil {
		t.Fatal("accepted a Codex update without compatible host support")
	}
	if err := ValidateStableMCPUpdate(current, []byte(`{"integrations_enabled":false}`), true, "", ""); err == nil {
		t.Fatal("accepted an update that removes a different provider's delivery")
	}
}
