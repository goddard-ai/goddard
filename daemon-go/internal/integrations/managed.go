package integrations

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ManagedMCP belongs to a single daemon route. A replacement can reuse a
// surviving provider's HTTP credential only for the same host session and
// assignment. Registration is delayed until durable admission succeeds.
type ManagedMCP struct {
	proxy                      *Proxy
	task, provider, assignment string
	ids                        []string
	launch                     storage.MCPLaunch
	current                    func(context.Context, string) bool
}

func (d *FileDelivery) Managed(proxy *Proxy, task, provider, assignment string, ids []string, codexStdio bool, authorize func(context.Context, string) bool) (*ManagedMCP, error) {
	if d == nil || proxy == nil || task == "" || assignment == "" || authorize == nil {
		return nil, errors.New("managed integration authority unavailable")
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	raw, err := d.snapshot()
	if err != nil {
		return nil, err
	}
	var settings enabledMCPSettings
	if json.Unmarshal(raw, &settings) != nil {
		return nil, errors.New("invalid integration settings")
	}
	if !settings.Enabled {
		ids = nil
	}
	stdio := provider == "codex" && codexStdio || d.SupportsStdio(provider) || provider == "deepSeek" && d.SupportsBridge(provider)
	httpCapable := provider == "codex" || provider == "deepSeek" && d.SupportsBridge(provider) || d.SupportsStdio(provider) && d.HTTP != nil && (provider == "goose" || d.HTTP.Supports(provider))
	// Never install a privileged fallback file for a managed session.
	if d.Handles(provider) {
		if err := d.syncProvider(provider, raw, true); err != nil {
			return nil, err
		}
	}
	projected := enabledMCPSettings{Enabled: true}
	target := []string{provider}
	includeHTTP := func(id string, providers []string) bool {
		// Override inherited HTTP servers even when the task lacks a grant.
		return httpCapable || slices.Contains(ids, id) || slices.Contains(acpProviders, provider) ||
			provider == "openCode" && (slices.Contains(providers, "openCode") || slices.Contains(providers, "openCode2"))
	}
	for _, entry := range settings.Integrations {
		if includeHTTP(entry.ID, entry.Providers) {
			entry.Providers = target
			projected.Integrations = append(projected.Integrations, entry)
		}
	}
	for _, server := range settings.Servers {
		granted := slices.Contains(ids, server.ID)
		if server.Transport == "http" {
			if !includeHTTP(server.ID, server.Providers) {
				continue
			}
		} else if !granted {
			continue
		}
		server.Providers = target
		projected.Servers = append(projected.Servers, server)
	}
	data, err := json.Marshal(projected)
	if err != nil {
		return nil, err
	}
	launch, err := selectMCPServers(data, provider, stdio, httpCapable, d.Address, "pending")
	if err != nil {
		return nil, errors.New("provider cannot enforce managed MCP permissions")
	}
	launch.ProxyToken = ""
	plan := &ManagedMCP{proxy: proxy, task: task, provider: provider, assignment: assignment, launch: launch}
	for id := range launch.HTTP {
		if slices.Contains(ids, id) {
			plan.ids = append(plan.ids, id)
		}
	}
	slices.Sort(plan.ids)
	plan.current = func(ctx context.Context, id string) bool {
		snapshot, err := d.Read()
		var now enabledMCPSettings
		return err == nil && json.Unmarshal(snapshot, &now) == nil && now.Enabled && authorize(ctx, id)
	}
	return plan, nil
}

// Bind uses the authenticated host's stable session identity, not the
// replaceable desktop connection. Tokens are never stored in daemon settings.
func (m *ManagedMCP) Bind(instance, session string) storage.MCPLaunch {
	if len(m.launch.HTTP) > 0 {
		identity, _ := json.Marshal([]any{"goddard/managed-mcp/v1", instance, session, m.task, m.provider, m.assignment, m.ids})
		mac := hmac.New(sha256.New, []byte(m.proxy.master))
		mac.Write(identity)
		m.launch.ProxyToken = "gms" + hex.EncodeToString(mac.Sum(nil))
	}
	return m.launch
}

func (m *ManagedMCP) Activate() {
	if m.launch.ProxyToken == "" {
		return
	}
	allowed := make(map[string]struct{}, len(m.ids))
	for _, id := range m.ids {
		allowed[id] = struct{}{}
	}
	p := m.proxy
	p.mu.Lock()
	defer p.mu.Unlock()
	for token, old := range p.grants {
		if old.task == m.task {
			delete(p.grants, token)
		}
	}
	p.grants[m.launch.ProxyToken] = grant{task: m.task, ids: allowed, scope: m}
}

// Retiring an old attachment must not withdraw a newer registration.
func (m *ManagedMCP) Revoke() {
	p := m.proxy
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.grants[m.launch.ProxyToken].scope == m {
		delete(p.grants, m.launch.ProxyToken)
	}
}
