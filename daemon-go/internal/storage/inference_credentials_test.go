package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
)

func ptrCredential(v string) *string { return &v }

func TestAbsorbInferenceCredentialsMigratesAndIsIdempotent(t *testing.T) {
	ctx := context.Background()
	secrets := &SecretStore{dir: filepath.Join(t.TempDir(), "secrets")}
	if err := secrets.Store(ctx, "inference.openrouter", "existing synthetic key"); err != nil {
		t.Fatal(err)
	}
	inference := map[string]*InferenceProviderSettings{
		"typeSafe":      {APIKey: ptrCredential("   "), CredentialConfigured: true},
		"vercelGateway": {APIKey: ptrCredential(" submitted synthetic key ")},
	}
	if err := secrets.Store(ctx, "inference.typesafe", "removed synthetic key"); err != nil {
		t.Fatal(err)
	}
	eval := &EvalCredentialSettings{VercelAPIKey: ptrCredential(" legacy synthetic key "), VercelTeamID: ptrCredential(" team-fixture "), CloudflareAPIToken: ptrCredential(" cloud synthetic key "), CloudflareAccountID: ptrCredential(" account-fixture ")}
	changed, err := AbsorbInferenceCredentials(ctx, inference, eval, secrets, nil)
	if err != nil || !changed {
		t.Fatalf("migration: %v %v", changed, err)
	}
	if _, ok := secrets.Read(ctx, "inference.typesafe"); ok {
		t.Fatal("empty provider key did not clear the store")
	}
	if value, ok := secrets.Read(ctx, "inference.vercel"); !ok || value != "legacy synthetic key" {
		t.Fatal("legacy credential did not take precedence")
	}
	if value, ok := secrets.Read(ctx, "inference.cloudflare"); !ok || value != "cloud synthetic key" {
		t.Fatal("legacy credential not migrated")
	}
	if inference["typeSafe"].CredentialConfigured || !inference["vercelGateway"].CredentialConfigured || !inference["cloudflare"].CredentialConfigured || !inference["openRouter"].CredentialConfigured {
		t.Fatal("configured flags do not reflect the store")
	}
	if inference["vercelGateway"].Config["team_id"] != "team-fixture" || inference["cloudflare"].Config["account_id"] != "account-fixture" {
		t.Fatal("legacy config not migrated")
	}
	document, err := json.Marshal(struct {
		Inference map[string]*InferenceProviderSettings `json:"inference"`
		Eval      *EvalCredentialSettings               `json:"eval"`
	}{inference, eval})
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(document), "synthetic key") || strings.Contains(string(document), "apiKey") || strings.Contains(string(document), "ApiKey") || strings.Contains(string(document), "ApiToken") {
		t.Fatal("credential was present in serialized settings")
	}
	changed, err = AbsorbInferenceCredentials(ctx, inference, eval, secrets, nil)
	if err != nil || changed {
		t.Fatalf("second migration: %v %v", changed, err)
	}
}

type failedInferenceStore struct{ writes int }

func (s *failedInferenceStore) Read(context.Context, string) (string, bool) { return "", false }
func (s *failedInferenceStore) Store(context.Context, string, string) error {
	s.writes++
	return errors.New("synthetic store failure")
}
func (s *failedInferenceStore) Remove(context.Context, string) {}

func TestAbsorbInferenceCredentialsFailureAndInvalidInput(t *testing.T) {
	ctx := context.Background()
	store := &failedInferenceStore{}
	inference := map[string]*InferenceProviderSettings{"typeSafe": {APIKey: ptrCredential("fixture"), CredentialConfigured: true}}
	invalid := map[string]*InferenceProviderSettings{"typeSafe": inference["typeSafe"], "unknown": {}}
	if _, err := AbsorbInferenceCredentials(ctx, invalid, nil, store, nil); err == nil || store.writes != 0 || inference["typeSafe"].APIKey == nil {
		t.Fatal("invalid input performed credential effects")
	}
	var failed []string
	changed, err := AbsorbInferenceCredentials(ctx, inference, nil, store, func(provider string) { failed = append(failed, provider) })
	if err != nil || !changed || store.writes != 1 || len(failed) != 1 || failed[0] != "typeSafe" || inference["typeSafe"].APIKey != nil || inference["typeSafe"].CredentialConfigured {
		t.Fatal("failed write left an unsafe settings document")
	}
}

func TestAbsorbLegacyBlankDoesNotClearExistingCredential(t *testing.T) {
	ctx := context.Background()
	secrets := &SecretStore{dir: filepath.Join(t.TempDir(), "secrets")}
	if err := secrets.Store(ctx, "inference.typesafe", "fixture"); err != nil {
		t.Fatal(err)
	}
	inference := map[string]*InferenceProviderSettings{}
	eval := &EvalCredentialSettings{TypeSafeAPIKey: ptrCredential("  ")}
	changed, err := AbsorbInferenceCredentials(ctx, inference, eval, secrets, nil)
	if err != nil || !changed || !inference["typeSafe"].CredentialConfigured {
		t.Fatal("blank legacy key cleared existing credential")
	}
}
