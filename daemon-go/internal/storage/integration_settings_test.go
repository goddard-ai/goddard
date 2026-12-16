package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestIntegrationSettingsValidationAndRestart(t *testing.T) {
	invalid := []string{`null`, `[{}]`, `[{"id":"x"}]`, `[{"id":"x","variantId":null}]`, `[{"id":"x","variantId":"v","auth":null}]`, `[{"id":"x","variantId":"v","auth":"future"}]`, `[{"id":"x","variantId":"v","providers":null}]`, `[{"id":"x","variantId":"v","providers":["future"]}]`, `[{"id":"x","id":"y","variantId":"v"}]`}
	for _, raw := range invalid {
		if _, err := decodeIntegrationSettings(json.RawMessage(raw)); err == nil {
			t.Fatal("invalid integration accepted")
		}
	}
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	secrets := NewFileOnlySecretStore(root)
	ctx := context.Background()
	owner, err := OpenPartialSettingsOwner(ctx, path, nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"fixture","variantId":"v"},{"id":"fixture","variantId":"v2","auth":"connected"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	before := owner.Get()
	owner, err = OpenPartialSettingsOwner(ctx, path, nil, PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, owner.Get(), before)
	var result struct {
		Integrations []IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(owner.Get(), &result) != nil || len(result.Integrations) != 2 || result.Integrations[0].Auth != "needsAuth" || result.Integrations[1].Auth != "connected" {
		t.Fatal("integration auth state lost")
	}
}
