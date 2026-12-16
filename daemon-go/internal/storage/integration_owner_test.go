package storage

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestIntegrationProviderOwnerPreservesFirstMatchAndOrdering(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, NewFileOnlySecretStore(root), nil)
	if err != nil {
		t.Fatal(err)
	}
	raw := []byte(`{"integrations":[{"id":"github","variantId":"first","auth":"connected"},{"id":"github","variantId":"second","auth":"ready","providers":["claude"]}]}`)
	if err = owner.Replace(ctx, raw, nil); err != nil {
		t.Fatal(err)
	}
	events := 0
	if err = owner.SetIntegrationProviders("github", json.RawMessage(`["openCode2","claude"]`), nil, func([]byte) { events++ }); err != nil {
		t.Fatal(err)
	}
	var result struct {
		Items []IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(owner.Get(), &result) != nil || len(result.Items) != 2 || len(result.Items[0].Providers) != 2 || result.Items[0].Providers[0] != "openCode" || result.Items[1].Providers[0] != "claude" {
		t.Fatal("integration update did not preserve selections")
	}
	before := string(owner.Get())
	if err = owner.SetIntegrationProviders("github", json.RawMessage(`["future"]`), nil, nil); err == nil || string(owner.Get()) != before {
		t.Fatal("invalid provider changed settings")
	}
	if err = owner.SetIntegrationProviders("github", json.RawMessage(`["claude"]`), func([]byte, []byte) error { return errors.New("fenced") }, nil); err == nil || string(owner.Get()) != before {
		t.Fatal("fenced update changed settings")
	}
	if err = owner.SetIntegrationProviders("missing", json.RawMessage(`[]`), nil, func([]byte) { events++ }); err != nil || events != 2 || string(owner.Get()) != before {
		t.Fatal("missing ID did not publish unchanged settings")
	}
}

func TestIntegrationDisconnectCommitsBeforeCredentialRemoval(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, NewFileOnlySecretStore(root), nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"github","variantId":"one"},{"id":"github","variantId":"two"},{"id":"other","variantId":"keep"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	removed, notified := false, false
	err = owner.DisconnectIntegration("github", nil, func() {
		var doc struct {
			Items []IntegrationSetting `json:"integrations"`
		}
		if json.Unmarshal(owner.Get(), &doc) != nil || len(doc.Items) != 1 || doc.Items[0].ID != "other" {
			t.Error("credential removed before settings commit")
		}
		removed = true
	}, func([]byte) {
		if !removed {
			t.Error("notified before credential removal")
		}
		notified = true
	})
	if err != nil || !removed || !notified {
		t.Fatal("disconnect did not complete")
	}
	before := string(owner.Get())
	removed = false
	notified = false
	err = owner.DisconnectIntegration("other", func([]byte, []byte) error { return errors.New("fenced") }, func() { removed = true }, func([]byte) { notified = true })
	if err == nil || removed || notified || string(owner.Get()) != before {
		t.Fatal("fenced disconnect produced effects")
	}
	blocker := filepath.Join(root, "not-directory")
	if err := os.WriteFile(blocker, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	owner.store.path = filepath.Join(blocker, "settings.json")
	err = owner.DisconnectIntegration("other", nil, func() { removed = true }, func([]byte) { notified = true })
	if err == nil || removed || notified || string(owner.Get()) != before {
		t.Fatal("failed persistence removed credential or published")
	}

}

func TestIntegrationConnectCredentialBeforeSettingsAndFailure(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	secrets := NewFileOnlySecretStore(root)
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"github","variantId":"old"},{"id":"github","variantId":"old2"},{"id":"other","variantId":"keep"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	before := string(owner.Get())
	notified := false
	credential := func() error { return secrets.Store(ctx, "github", `{"kind":"apiKey","key":"synthetic"}`) }
	if err = owner.ConnectIntegration("github", "default", json.RawMessage(`["unknown"]`), nil, credential, nil); err == nil {
		t.Fatal("invalid provider accepted")
	}
	if _, ok := secrets.Read(ctx, "github"); ok || string(owner.Get()) != before {
		t.Fatal("invalid connect had effects")
	}
	err = owner.ConnectIntegration("github", "default", json.RawMessage(`["claude"]`), nil, credential, func(snapshot []byte) {
		_, ok := secrets.Read(ctx, "github")
		if !ok {
			t.Error("notification preceded credential storage")
		}
		var doc struct {
			Items []IntegrationSetting `json:"integrations"`
		}
		if json.Unmarshal(snapshot, &doc) != nil || len(doc.Items) != 2 || doc.Items[0].ID != "other" || doc.Items[1].ID != "github" || doc.Items[1].Auth != "connected" {
			t.Error("connect did not replace old selections")
		}
		notified = true
	})
	if err != nil || !notified {
		t.Fatal("connect failed")
	}
	before = string(owner.Get())
	notified = false
	blocker := filepath.Join(root, "not-directory-connect")
	if err = os.WriteFile(blocker, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	owner.store.path = filepath.Join(blocker, "settings.json")
	err = owner.ConnectIntegration("github", "default", json.RawMessage(`[]`), nil, func() error { return secrets.Store(ctx, "github", `{"kind":"apiKey","key":"synthetic-replaced"}`) }, func([]byte) { notified = true })
	stored, ok := secrets.Read(ctx, "github")
	if err == nil || notified || string(owner.Get()) != before || !ok || !strings.Contains(stored, "synthetic-replaced") {
		t.Fatal("failed settings write had incorrect credential ordering")
	}
}

func TestIntegrationAuthCompletionCredentialFailureOrdering(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	secrets := NewFileOnlySecretStore(root)
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"linear","variantId":"read-only","auth":"needsAuth"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	before := string(owner.Get())
	err = owner.CompleteIntegrationAuth("linear", func() error { return errors.New("synthetic credential failure") })
	if err == nil || string(owner.Get()) != before {
		t.Fatal("failed credential write changed settings")
	}
	blocker := filepath.Join(root, "auth-not-directory")
	if err = os.WriteFile(blocker, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	owner.store.path = filepath.Join(blocker, "settings.json")
	err = owner.CompleteIntegrationAuth("linear", func() error {
		return secrets.Store(ctx, "linear", `{"kind":"oAuth","client_id":"synthetic","access_token":"synthetic","token_endpoint":"https://example.invalid"}`)
	})
	if _, ok := secrets.Read(ctx, "linear"); err == nil || !ok || string(owner.Get()) != before {
		t.Fatal("settings failure did not retain credential and previous snapshot")
	}
}

func TestIntegrationAuthCompletionAfterDisconnectMatchesRustOrdering(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	secrets := NewFileOnlySecretStore(root)
	owner, err := OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"linear","variantId":"read-only","auth":"needsAuth"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	if err = owner.DisconnectIntegration("linear", nil, nil, nil); err != nil {
		t.Fatal(err)
	}
	if err = owner.CompleteIntegrationAuth("linear", func() error {
		return secrets.Store(ctx, "linear", `{"kind":"oAuth","client_id":"synthetic","access_token":"synthetic","token_endpoint":"https://example.invalid"}`)
	}); err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Items []IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(owner.Get(), &doc) != nil || len(doc.Items) != 0 {
		t.Fatal("completion re-added disconnected settings")
	}
	if _, ok := secrets.Read(ctx, "linear"); !ok {
		t.Fatal("completion did not preserve Rust credential ordering")
	}
}
