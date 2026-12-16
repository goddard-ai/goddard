package storage

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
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
