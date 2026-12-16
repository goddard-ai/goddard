package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestComputerAppGrantsValidateAndPersistLegacyVerification(t *testing.T) {
	for _, raw := range []string{`null`, `[null]`, `[{}]`, `[{"bundleId":null,"appName":"a"}]`, `[{"bundleId":"a"}]`, `[{"bundleId":"a","appName":"a","verified":null}]`, `[{"bundleId":"a","bundleId":"b","appName":"a"}]`} {
		if _, err := decodeComputerAppGrants(json.RawMessage(raw)); err == nil {
			t.Fatal("invalid app grants accepted")
		}
	}
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	secrets := NewFileOnlySecretStore(root)
	codec := PartialDaemonSettingsCodec{}
	owner, err := OpenPartialSettingsOwner(ctx, path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	raw := []byte(`{"computer_use_allowed_apps":[{"bundleId":"synthetic","appName":"Fixture"},{"bundleId":"synthetic","appName":"Duplicate","verified":true}]}`)
	if err = owner.Replace(ctx, raw, nil); err != nil {
		t.Fatal(err)
	}
	before := owner.Get()
	reopened, err := OpenPartialSettingsOwner(ctx, path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, reopened.Get(), before)
	var got struct {
		Grants []ComputerAppGrant `json:"computer_use_allowed_apps"`
	}
	if json.Unmarshal(reopened.Get(), &got) != nil || len(got.Grants) != 2 || got.Grants[0].Verified || !got.Grants[1].Verified {
		t.Fatal("legacy verification or duplicate grant was changed")
	}
}
