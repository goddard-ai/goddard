package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCandidateConnectIntegrationStoresKeyOutsideSettings(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	if err := os.WriteFile(path, []byte(`{"integrations_enabled":true}`), 0600); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	credentials := &integrations.CredentialManager{Store: storage.NewFileOnlySecretStore(root)}
	settings := &CandidateSettingsBackend{
		Read: func() ([]byte, error) { return os.ReadFile(path) },
		Hub:  hub,
		ConnectIntegration: func(ctx context.Context, current []byte, id, variant, key string, providers json.RawMessage) (json.RawMessage, error) {
			selected, err := integrations.CatalogVariantID(id, variant)
			if err != nil {
				return nil, err
			}
			return storage.ConnectCandidateIntegration(path, current, id, selected, providers, func(current, next []byte) error {
				return integrations.ValidateStableMCPUpdate(current, next, true, "127.0.0.1:12345", "fixture")
			}, func() error {
				return credentials.StoreAPIKey(ctx, id, key)
			})
		},
	}
	request := func(value string) transport.Request {
		return transport.Request{Command: json.RawMessage(value)}
	}
	const syntheticKey = "fixture-provider-key"
	incompatible := request(`{"type":"connectIntegration","id":"github","variantId":"default","providers":["claude"],"apiKey":"fixture-provider-key"}`)
	if _, err := settings.Handle(t.Context(), incompatible, ""); err == nil {
		t.Fatal("unsupported provider assignment succeeded")
	}
	if key, err := credentials.AccessToken(t.Context(), "github"); err != nil || key != nil {
		t.Fatal("rejected assignment stored a credential")
	}
	connect := request(`{"type":"connectIntegration","id":"github","variantId":"legacy","providers":["codex"],"apiKey":"fixture-provider-key"}`)
	if _, err := settings.Handle(t.Context(), connect, "agent"); err == nil {
		t.Fatal("agent credential connected an integration")
	}
	if _, err := settings.Handle(t.Context(), connect, ""); err != nil {
		t.Fatal(err)
	}
	key, err := credentials.AccessToken(t.Context(), "github")
	if err != nil || key == nil || *key != syntheticKey {
		t.Fatal("configured integration credential was not stored")
	}
	saved, err := os.ReadFile(path)
	if err != nil || strings.Contains(string(saved), syntheticKey) {
		t.Fatal("integration key leaked into settings")
	}
	catalog, err := settings.Handle(t.Context(), request(`{"type":"listIntegrations"}`), "")
	if err != nil || strings.Contains(string(catalog), syntheticKey) || !strings.Contains(string(catalog), `"configured":{"id":"github","variantId":"default","providers":["codex"],"auth":"connected"}`) {
		t.Fatal("catalog did not report a connected integration without its key")
	}
}
