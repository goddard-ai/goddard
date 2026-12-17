package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestComputerAppGrantDecodesLegacyTeamID(t *testing.T) {
	grants, err := decodeComputerAppGrants(json.RawMessage(`[{"bundleId":"example.app","teamId":"legacy-team","appName":"Example"}]`))
	if err != nil || len(grants) != 1 {
		t.Fatalf("decode legacy grant: %+v, %v", grants, err)
	}
	if grants[0].BundleID != "example.app" || grants[0].AppName != "Example" || grants[0].Verified {
		t.Fatalf("unexpected legacy grant: %+v", grants[0])
	}
	encoded, err := json.Marshal(grants[0])
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	if _, exists := fields["teamId"]; exists {
		t.Fatalf("legacy teamId was retained: %s", encoded)
	}
}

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
