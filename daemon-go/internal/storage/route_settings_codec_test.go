package storage

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestRoutingSettingsMatchRustSerialization(t *testing.T) {
	input := []byte(`{"route_classes":{"routine":{"provider":"openCode2","model":"fixture-model","effort":null},"general":{},"hard":{"provider":"devin","effort":"high"}},"provider_route_classes":{"openCode2":{"demanding":{"model":"fixture-other"}},"codex":{}},"future_setting":{"keep":true},"auto_prompts":[]}`)
	codec := PartialDaemonSettingsCodec{Development: true}
	got, changed, err := codec.Decode(input)
	if err != nil || changed {
		t.Fatalf("decode: %v %v", changed, err)
	}
	want, err := os.ReadFile(filepath.Join("testdata", "rust-settings-routing.json"))
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, got, want)
}

func TestRoutingSettingsRejectInvalidAndResolveAliasCollisions(t *testing.T) {
	codec := PartialDaemonSettingsCodec{}
	for _, raw := range []string{`{"route_classes":null}`, `{"route_classes":{"unknown":{}}}`, `{"route_classes":{"easy":{"provider":null}}}`, `{"route_classes":{"easy":{"model":false}}}`, `{"provider_route_classes":{"codex":null}}`, `{"provider_route_classes":{"unknown":{}}}`, `{"route_classes":{"easy":{"provider":"unknown"}}}`} {
		if _, _, err := codec.Decode([]byte(raw)); err == nil || errors.Is(err, ErrSettingsUnsupported) {
			t.Fatalf("invalid route accepted: %v", err)
		}
	}
	for _, tc := range []struct{ raw, want string }{
		{`{"route_classes":{"routine":{"provider":"devin"},"easy":{"provider":"claude"}}}`, `{"easy":{"provider":"claude"}}`},
		{`{"route_classes":{"easy":{"provider":"claude"},"routine":{"provider":"devin"}}}`, `{"easy":{"provider":"devin"}}`},
		{`{"provider_route_classes":{"openCode":{"hard":{"provider":"claude"}},"openCode2":{"easy":{"provider":"devin"}}}}`, `{"openCode":{"easy":{"provider":"devin"}}}`},
	} {
		got, _, err := codec.Decode([]byte(tc.raw))
		if err != nil {
			t.Fatalf("alias collision: %v", err)
		}
		var doc map[string]json.RawMessage
		if json.Unmarshal(got, &doc) != nil {
			t.Fatal("invalid settings")
		}
		field := "route_classes"
		if len(doc["provider_route_classes"]) > 0 {
			field = "provider_route_classes"
		}
		equalSettingsJSON(t, doc[field], []byte(tc.want))
	}

}

func TestRoutingSettingsSurviveOwnerRestart(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	codec := PartialDaemonSettingsCodec{}
	owner, err := OpenPartialSettingsOwner(context.Background(), path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	input := []byte(`{"route_classes":{"general":{"provider":"devin","model":"fixture-model"}},"provider_route_classes":{"codex":{"hard":{"provider":"codex","effort":"high"}}}}`)
	if err = owner.Replace(context.Background(), input, nil); err != nil {
		t.Fatal(err)
	}
	expected := owner.Get()
	owner, err = OpenPartialSettingsOwner(context.Background(), path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, owner.Get(), expected)
}
