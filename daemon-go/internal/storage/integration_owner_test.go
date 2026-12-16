package storage

import (
	"context"
	"encoding/json"
	"errors"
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
