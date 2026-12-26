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
			return storage.ConnectCandidateIntegration(path, current, id, selected, "connected", providers, func(current, next []byte) error {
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

func TestCandidateOAuthPendingSelectionBlocksStaleResults(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	if err := os.WriteFile(path, []byte(`{}`), 0600); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	var started int
	validate := func(_, _ []byte) error { return nil }
	settings := &CandidateSettingsBackend{
		Read: func() ([]byte, error) { return os.ReadFile(path) },
		Hub:  hub,
		BeginIntegrationAuth: func(id string) error {
			started++
			snapshot, err := os.ReadFile(path)
			if err != nil {
				return err
			}
			items, err := storage.ReadIntegrationSettings(snapshot)
			if err != nil || len(items) != 1 || items[0].ID != id || items[0].Auth != "needsAuth" {
				t.Fatal("OAuth started before its selection was saved")
			}
			return nil
		},
		ConnectIntegration: func(_ context.Context, current []byte, id, variant, key string, providers json.RawMessage) (json.RawMessage, error) {
			if key != "" {
				t.Fatal("browser flow supplied an API key")
			}
			return storage.ConnectCandidateIntegration(path, current, id, variant, "needsAuth", providers, validate, nil)
		},
	}
	for _, command := range []string{
		`{"type":"connectIntegration","id":"linear","variantId":"read-only","providers":["codex"]}`,
		`{"type":"startIntegrationAuth","id":"linear"}`,
	} {
		if _, err := settings.Handle(t.Context(), transport.Request{Command: json.RawMessage(command)}, ""); err != nil {
			t.Fatal(err)
		}
	}
	if started != 2 {
		t.Fatal("connect or retry did not start authorization")
	}
	stored := 0
	complete := func(variant string) error {
		return settings.CompleteIntegrationAuth(func(current []byte) (json.RawMessage, error) {
			return storage.CompleteCandidateIntegrationAuth(path, current, "linear", variant, func() error {
				stored++
				return nil
			})
		})
	}
	if err := complete("read-write"); err == nil || stored != 0 {
		t.Fatal("stale authorization wrote a credential")
	}
	if err := complete("read-only"); err != nil || stored != 1 {
		t.Fatalf("selected integration did not complete authorization: %v", err)
	}
	snapshot, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	items, err := storage.ReadIntegrationSettings(snapshot)
	if err != nil || len(items) != 1 || items[0].Auth != "connected" {
		t.Fatal("authorization did not persist its connected status")
	}
}
