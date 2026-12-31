package integrations

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"
)

func TestManagedMCPScopeLifecycle(t *testing.T) {
	const settings = `{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","headers":{"Authorization":"private-upstream"}},{"id":"denied","transport":"http","url":"https://example.invalid","providers":["codex"]},{"id":"local","transport":"stdio","command":"fixture"},{"id":"no","transport":"stdio","command":"denied-command","providers":["codex"]}]}`
	current := settings
	allowed := true
	d := FileDelivery{Home: t.TempDir(), Address: "127.0.0.1:12345", Token: "fixture-master", Read: func() ([]byte, error) { return []byte(current), nil }}
	p, err := NewProxy(d.Token, func(context.Context, string) (*Upstream, error) { return nil, nil })
	if err != nil {
		t.Fatal(err)
	}
	plan := func(assignment string) *ManagedMCP {
		m, err := d.Managed(p, "task", "codex", assignment, []string{"local", "remote"}, true, func(context.Context, string) bool { return allowed })
		if err != nil {
			t.Fatal(err)
		}
		return m
	}
	first := plan("one")
	launch := first.Bind("host", "runtime")
	token := launch.ProxyToken
	raw, _ := json.Marshal(launch)
	if !strings.HasPrefix(token, "gms") || len(launch.HTTP) != 2 || len(launch.Stdio) != 1 || launch.Stdio[0].ID != "local" || strings.Contains(string(raw), "private-upstream") || strings.Contains(string(raw), "fixture-master") || strings.Contains(string(raw), "denied-command") {
		t.Fatal("unexpected scoped launch")
	}
	check := func(token, id string, want int) {
		t.Helper()
		req := httptest.NewRequest("POST", "/mcp/"+id, nil)
		req.Header.Set("Authorization", "Bearer "+token)
		rec := httptest.NewRecorder()
		p.ServeHTTP(rec, req)
		if rec.Code != want {
			t.Fatalf("%s: got %d want %d", id, rec.Code, want)
		}
	}
	check(token, "remote", http.StatusUnauthorized)
	first.Activate()
	check(token, "remote", http.StatusNotFound)
	check(token, "denied", http.StatusUnauthorized)
	check(token, "local", http.StatusUnauthorized)
	allowed = false
	check(token, "remote", http.StatusUnauthorized)
	allowed = true
	replacement := plan("one")
	if replacement.Bind("host", "runtime").ProxyToken != token {
		t.Fatal("reattachment changed token")
	}
	replacement.Activate()
	first.Revoke()
	check(token, "remote", http.StatusNotFound)
	next := plan("two")
	newer := next.Bind("host", "runtime").ProxyToken
	if newer == token {
		t.Fatal("replacement assignment retained token")
	}
	next.Activate()
	check(token, "remote", http.StatusUnauthorized)
	check(newer, "remote", http.StatusNotFound)
	current = strings.Replace(settings, "true", "false", 1)
	check(newer, "remote", http.StatusUnauthorized)
	disabled := plan("two")
	data := disabled.Bind("host", "other")
	disabled.Activate()
	if len(data.Stdio) != 0 || len(data.HTTP) != 2 {
		t.Fatal("disabled launch failed to override inherited HTTP entries")
	}
	current = settings
	check(data.ProxyToken, "remote", http.StatusUnauthorized)
	check(newer, "remote", http.StatusUnauthorized)
	disabled.Revoke()
	if len(p.grants) != 0 {
		t.Fatal("unreleased scope")
	}
}

func TestManagedMCPRequiresSessionDelivery(t *testing.T) {
	d := FileDelivery{Home: t.TempDir(), ACPStdio: true, HTTP: OpenCapabilities(filepath.Join(t.TempDir(), "capabilities.json")), Address: "127.0.0.1:12345", Token: "fixture", Read: func() ([]byte, error) {
		return []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid","providers":["openCode2","claude"]}]}`), nil
	}}
	proxy, err := NewProxy(d.Token, func(context.Context, string) (*Upstream, error) { return nil, nil })
	if err != nil {
		t.Fatal(err)
	}
	authorize := func(context.Context, string) bool { return true }
	for _, provider := range []string{"claude", "openCode", "cursor"} {
		if _, err = d.Managed(proxy, "task", provider, "one", nil, true, authorize); err == nil {
			t.Fatalf("unscoped %s", provider)
		}
	}
	if err = d.RecordHTTP("cursor", true); err != nil {
		t.Fatal(err)
	}
	m, err := d.Managed(proxy, "task", "cursor", "one", nil, true, authorize)
	if err != nil {
		t.Fatal(err)
	}
	launch := m.Bind("host", "runtime")
	m.Activate()
	defer m.Revoke()
	if len(launch.HTTP) != 1 || proxy.permits(launch.ProxyToken, "remote") {
		t.Fatal("denied endpoint not overridden")
	}
}
