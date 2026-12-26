package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// PartialSettingsBackend exposes the supported settings subset only in the
// isolated fixture. Runtime services absent from the fixture remain fenced.
type PartialSettingsBackend struct {
	Owner                         *storage.PartialSettingsOwner
	Hub                           *transport.Hub
	Fallback                      transport.RequestBackend
	ValidateMCPUpdate             func(current, proposed []byte) error
	ValidateIntegrationProviders  func(id string, current, proposed []byte) error
	ValidateIntegrationDisconnect func(id string, current, proposed []byte) error
	RemoveIntegrationCredential   func(context.Context, string) error
	StoreIntegrationAPIKey        func(context.Context, string, string) error
	BeginIntegrationOAuth         func(string) error
	SyncProviderFiles             func(settings []byte) error
	OnProviderSyncError           func(error)
}

func (b *PartialSettingsBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	header, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(header["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "getSettings" && kind != "updateSettings" && kind != "listIntegrations" && kind != "setIntegrationProviders" && kind != "disconnectIntegration" && kind != "connectIntegration" && kind != "startIntegrationAuth" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	names := []string{"type"}
	if kind == "updateSettings" {
		names = append(names, "settings")
	}
	if kind == "setIntegrationProviders" {
		names = append(names, "id", "providers")
	}
	if kind == "disconnectIntegration" || kind == "startIntegrationAuth" {
		names = append(names, "id")
	}
	if kind == "connectIntegration" {
		names = append(names, "id", "variantId", "providers", "apiKey")
	}

	fields, err := exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if b.Owner == nil || b.Hub == nil {
		return nil, errors.New("settings service is unavailable")
	}
	if kind == "listIntegrations" {
		return integrationCatalogResponse(b.Owner.Get())
	}
	if kind == "startIntegrationAuth" {
		if b.BeginIntegrationOAuth == nil {
			return nil, errors.New("fixture browser authorization is not yet supported")
		}
		var id *string
		if json.Unmarshal(fields["id"], &id) != nil || id == nil {
			return nil, errors.New("invalid integration authorization request")
		}
		if err := b.BeginIntegrationOAuth(*id); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "connectIntegration" {
		if b.ValidateIntegrationDisconnect == nil || b.ValidateIntegrationProviders == nil || b.StoreIntegrationAPIKey == nil || b.SyncProviderFiles == nil {
			return nil, errors.New("fixture does not support requested settings effects")
		}
		var id, variant, key *string
		if json.Unmarshal(fields["id"], &id) != nil || id == nil || json.Unmarshal(fields["variantId"], &variant) != nil || variant == nil || len(fields["providers"]) == 0 {
			return nil, errors.New("invalid integration connect request")
		}
		if raw := fields["apiKey"]; len(raw) > 0 && json.Unmarshal(raw, &key) != nil {
			return nil, errors.New("invalid integration connect request")
		}
		selected, err := integrations.CatalogVariantID(*id, *variant)
		if err != nil {
			return nil, err
		}
		useOAuth := key == nil || strings.TrimSpace(*key) == ""
		if useOAuth && b.BeginIntegrationOAuth == nil {
			return nil, errors.New("fixture browser authorization is not yet supported")
		}
		validate := func(current, proposed []byte) error {
			if err := b.ValidateIntegrationDisconnect(*id, current, proposed); err != nil {
				return err
			}
			return b.ValidateIntegrationProviders(*id, current, proposed)
		}
		var launchErr error
		publish := func(settings []byte) {
			_ = b.Hub.BroadcastSettingsChanged(settings, transport.SubscriptionFromContext(ctx))
			if useOAuth {
				launchErr = b.BeginIntegrationOAuth(*id)
				if launchErr != nil {
					return
				}
			}
			if err := b.SyncProviderFiles(settings); err != nil && b.OnProviderSyncError != nil {
				b.OnProviderSyncError(err)
			}
		}
		if useOAuth {
			err = b.Owner.ConnectOAuthIntegration(*id, selected, fields["providers"], validate, publish)
		} else {
			err = b.Owner.ConnectIntegration(*id, selected, fields["providers"], validate, func() error { return b.StoreIntegrationAPIKey(ctx, *id, *key) }, publish)
		}
		if err == nil && launchErr != nil {
			err = launchErr
		}
		if err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "disconnectIntegration" {
		if b.ValidateIntegrationDisconnect == nil || b.RemoveIntegrationCredential == nil || b.SyncProviderFiles == nil {
			return nil, errors.New("fixture does not support requested settings effects")
		}
		var id *string
		if json.Unmarshal(fields["id"], &id) != nil || id == nil {
			return nil, errors.New("invalid integration disconnect request")
		}
		err := b.Owner.DisconnectIntegration(*id, func(current, proposed []byte) error { return b.ValidateIntegrationDisconnect(*id, current, proposed) }, func() {
			if err := b.RemoveIntegrationCredential(context.Background(), *id); err != nil && b.OnProviderSyncError != nil {
				b.OnProviderSyncError(err)
			}
		}, func(settings []byte) { b.publishSettings(ctx, settings) })
		if err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "setIntegrationProviders" {
		if b.ValidateIntegrationProviders == nil || b.SyncProviderFiles == nil {
			return nil, errors.New("fixture does not support requested settings effects")
		}
		var id *string
		if json.Unmarshal(fields["id"], &id) != nil || id == nil || len(fields["providers"]) == 0 {
			return nil, errors.New("invalid integration provider request")
		}
		err := b.Owner.SetIntegrationProviders(*id, fields["providers"], func(current, proposed []byte) error { return b.ValidateIntegrationProviders(*id, current, proposed) }, func(settings []byte) { b.publishSettings(ctx, settings) })
		if err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "getSettings" {
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "settings", "settings": json.RawMessage(b.Owner.Get())}})
	}
	if len(fields["settings"]) == 0 {
		return nil, errors.New("invalid settings document")
	}
	err = b.Owner.ReplaceChecked(ctx, fields["settings"], func(current, proposed []byte) error {
		return checkFixtureSettingsEffects(current, proposed, b.ValidateMCPUpdate)
	}, func(settings []byte) {
		b.publishSettings(ctx, settings)
	})
	if err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func (b *PartialSettingsBackend) publishSettings(ctx context.Context, settings []byte) {
	if b.SyncProviderFiles != nil {
		if err := b.SyncProviderFiles(settings); err != nil && b.OnProviderSyncError != nil {
			b.OnProviderSyncError(err)
		}
	}
	_ = b.Hub.BroadcastSettingsChanged(settings, transport.SubscriptionFromContext(ctx))
}

// The fixture has no host-wake, agent admission, sandbox or auto-prompt owner.
// Reject activating them before any credential write or settings publication.
func checkFixtureSettingsEffects(current, proposed []byte, validateMCP func([]byte, []byte) error) error {
	var oldFields, newFields map[string]json.RawMessage
	if json.Unmarshal(current, &oldFields) != nil || json.Unmarshal(proposed, &newFields) != nil {
		return errors.New("invalid settings document")
	}
	if !bytes.Equal(oldFields["integrations"], newFields["integrations"]) || !bytes.Equal(oldFields["integrations_enabled"], newFields["integrations_enabled"]) || !bytes.Equal(oldFields["integrations_proxy_token"], newFields["integrations_proxy_token"]) {
		return errors.New("fixture does not support requested settings effects")
	}
	if !bytes.Equal(oldFields["mcp_servers"], newFields["mcp_servers"]) {
		if validateMCP == nil {
			return errors.New("fixture does not support requested settings effects")
		}
		if err := validateMCP(current, proposed); err != nil {
			return err
		}
	}
	var settings struct {
		KeepAwake      bool    `json:"keep_awake"`
		ComputerUse    bool    `json:"computer_use_enabled"`
		AgentTools     bool    `json:"agent_tools_enabled"`
		SandboxDefault bool    `json:"sandbox_default_enabled"`
		IdleTimeout    *uint64 `json:"runtime_idle_timeout_secs"`
		MemoryLimit    *uint64 `json:"agent_memory_limit_mb"`
		AutoPrompts    []struct {
			Enabled bool `json:"enabled"`
		} `json:"auto_prompts"`
	}
	if json.Unmarshal(proposed, &settings) != nil {
		return errors.New("invalid settings document")
	}
	if settings.KeepAwake || settings.ComputerUse || settings.AgentTools || settings.SandboxDefault || settings.IdleTimeout != nil || settings.MemoryLimit != nil {
		return errors.New("fixture does not support requested settings effects")
	}
	for _, rule := range settings.AutoPrompts {
		if rule.Enabled {
			return errors.New("fixture does not support requested settings effects")
		}
	}
	return nil
}

// FixtureDraftsEnabled reads the current experiment after each settings update.
func FixtureDraftsEnabled(owner *storage.PartialSettingsOwner) bool {
	if owner == nil {
		return false
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(owner.Get(), &fields) != nil {
		return false
	}
	return bytes.Equal(bytes.TrimSpace(fields["composer_drafts_experiment_enabled"]), []byte("true"))
}

func integrationCatalogResponse(settings []byte) (json.RawMessage, error) {
	snapshots, err := integrations.CatalogSnapshots(settings)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "integrations", "snapshots": snapshots}})
}
