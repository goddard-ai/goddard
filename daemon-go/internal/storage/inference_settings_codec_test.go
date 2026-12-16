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

func TestInferenceSettingsDecodeMatchesRustSerialization(t *testing.T) {
	raw := []byte(`{"inference":{"typeSafe":{"apiKey":"synthetic-input","credentialConfigured":true,"config":{"region":"test"}},"openRouter":{}},"eval":{"backend":"cloudflare","cloudflareAccountId":"synthetic-account","cloudflareApiToken":"synthetic-token"},"future_setting":{"keep":true},"auto_prompts":[]}`)
	codec := PartialDaemonSettingsCodec{Development: true}
	if _, _, err := codec.Decode(raw); !errors.Is(err, ErrSettingsUnsupported) {
		t.Fatal("staged credentials passed the public codec")
	}
	got, changed, err := codec.decode(raw, true)
	if err != nil || changed {
		t.Fatalf("decode: %v %v", changed, err)
	}
	want, err := os.ReadFile(filepath.Join("testdata", "rust-settings-inference.json"))
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, got, want)
}

func TestInferenceSettingsAbsorbBeforePublication(t *testing.T) {
	ctx := context.Background()
	codec := PartialDaemonSettingsCodec{Development: true}
	secrets := &SecretStore{dir: filepath.Join(t.TempDir(), "secrets")}
	raw := []byte(`{"inference":{"typeSafe":{"apiKey":"  synthetic-input  ","credentialConfigured":false}},"eval":{"backend":"cloudflare","cloudflareAccountId":"  synthetic-account  ","cloudflareApiToken":"  synthetic-token  "},"future_setting":{"keep":true},"auto_prompts":[]}`)
	safe, changed, err := codec.AbsorbInferenceSettingsDocument(ctx, raw, secrets, nil)
	if err != nil || !changed {
		t.Fatalf("absorb: %v %v", changed, err)
	}
	if strings.Contains(string(safe), "synthetic-input") || strings.Contains(string(safe), "synthetic-token") || strings.Contains(string(safe), "apiKey") || strings.Contains(string(safe), "ApiToken") {
		t.Fatal("credential leaked into settings")
	}
	var document struct {
		Inference map[string]InferenceProviderSettings `json:"inference"`
		Eval      struct {
			Provider string `json:"provider"`
		} `json:"eval"`
		Future map[string]bool `json:"future_setting"`
	}
	if json.Unmarshal(safe, &document) != nil || !document.Inference["typeSafe"].CredentialConfigured || !document.Inference["cloudflare"].CredentialConfigured || document.Inference["cloudflare"].Config["account_id"] != "synthetic-account" || document.Eval.Provider != "cloudflare" || !document.Future["keep"] {
		t.Fatal("absorbed settings incorrect")
	}
	if value, ok := secrets.Read(ctx, "inference.typesafe"); !ok || value != "synthetic-input" {
		t.Fatal("provider credential not stored")
	}
	if value, ok := secrets.Read(ctx, "inference.cloudflare"); !ok || value != "synthetic-token" {
		t.Fatal("legacy credential not stored")
	}
	if _, _, err = codec.Decode(safe); err != nil {
		t.Fatalf("sanitized document rejected: %v", err)
	}
	_, changed, err = codec.AbsorbInferenceSettingsDocument(ctx, safe, secrets, nil)
	if err != nil || changed {
		t.Fatalf("second absorb: %v %v", changed, err)
	}
}

func TestInferenceSettingsValidateBeforeCredentialEffects(t *testing.T) {
	codec := PartialDaemonSettingsCodec{}
	for _, raw := range []string{
		`{"inference":{"typeSafe":{"apiKey":"synthetic"}},"custom_commands":[{}]}`,
		`{"inference":{"typeSafe":{"apiKey":"synthetic"}},"qa_branch":false}`,
		`{"inference":{"typeSafe":{"apiKey":"synthetic"}},"eval":{"provider":"cloudflare","backend":"typeSafe"}}`,
		`{"inference":{"unknown":{"apiKey":"synthetic"}}}`,
		`{"inference":{"typeSafe":{"credentialConfigured":null}}}`,
		`{"inference":{"typeSafe":{"config":{"region":null}}}}`,
	} {
		store := &failedInferenceStore{}
		if _, _, err := codec.AbsorbInferenceSettingsDocument(context.Background(), []byte(raw), store, nil); err == nil || store.writes != 0 {
			t.Fatal("invalid document caused credential side effects")
		}
	}
}
