package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestCandidateSettingsPreservesPrivateAndUnknownFields(t *testing.T) {
	secrets := NewFileOnlySecretStore(t.TempDir())
	path := filepath.Join(t.TempDir(), "settings.json")
	current := []byte(`{"integrations_proxy_token":"test-token","future_setting":42}`)
	view, err := (PartialDaemonSettingsCodec{}).PublicDocument(current)
	if err != nil {
		t.Fatal(err)
	}
	var request map[string]json.RawMessage
	if err := json.Unmarshal(view, &request); err != nil {
		t.Fatal(err)
	}
	request[ComposerDraftsSetting] = json.RawMessage(`true`)
	update, _ := json.Marshal(request)
	if _, err := SaveCandidateSettings(t.Context(), path, current, update, nil, secrets); err != nil {
		t.Fatal(err)
	}
	saved, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(saved, &fields); err != nil {
		t.Fatal(err)
	}
	if string(fields["integrations_proxy_token"]) != `"test-token"` || string(fields["future_setting"]) != "42" || string(fields[ComposerDraftsSetting]) != "true" {
		t.Fatal("settings write failed to preserve the original document")
	}
	request["subagents_enabled"] = json.RawMessage(`true`)
	request["keep_awake"] = json.RawMessage(`true`)
	request["disabled_providers"] = json.RawMessage(`["amp"]`)
	request["provider_binary_overrides"] = json.RawMessage(`{"codex":"/fixture/codex"}`)
	request["title_models"] = json.RawMessage(`{"codex":"example"}`)
	request["qa_branch"] = json.RawMessage(`"staging"`)
	update, _ = json.Marshal(request)
	view, err = SaveCandidateSettings(t.Context(), path, saved, update, nil, secrets)
	if err != nil {
		t.Fatal(err)
	}
	saved, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	for _, raw := range [][]byte{saved, view} {
		var result map[string]json.RawMessage
		if err := json.Unmarshal(raw, &result); err != nil {
			t.Fatal(err)
		}
		for _, key := range []string{"subagents_enabled", "keep_awake", "disabled_providers", "provider_binary_overrides", "title_models", "qa_branch"} {
			var compact bytes.Buffer
			if json.Compact(&compact, result[key]) != nil || compact.String() != string(request[key]) {
				t.Fatal("setting not persisted", key)
			}
		}
	}
	request["computer_use_enabled"] = json.RawMessage(`true`)
	request["computer_use_experiment_enabled"] = json.RawMessage(`true`)
	request["computer_use_allowed_apps"] = json.RawMessage(`[{"bundleId":"fixture","appName":"Fixture","verified":true}]`)
	update, _ = json.Marshal(request)
	view, err = SaveCandidateSettings(t.Context(), path, saved, update, nil, secrets)
	if err != nil {
		t.Fatal(err)
	}
	saved, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	for _, raw := range [][]byte{view, saved} {
		var cfg struct {
			Enabled    bool               `json:"computer_use_enabled"`
			Experiment bool               `json:"computer_use_experiment_enabled"`
			Grants     []ComputerAppGrant `json:"computer_use_allowed_apps"`
		}
		if json.Unmarshal(raw, &cfg) != nil || !cfg.Enabled || !cfg.Experiment || len(cfg.Grants) != 1 || !cfg.Grants[0].Verified || cfg.Grants[0].BundleID != "fixture" {
			t.Fatal("computer settings not saved")
		}
	}
	request["sandbox_default_enabled"] = json.RawMessage(`true`)
	update, _ = json.Marshal(request)
	if _, err := SaveCandidateSettings(t.Context(), path, saved, update, nil, secrets); err == nil {
		t.Fatal("unimplemented setting change succeeded")
	}
}

func TestCandidateIntegrationDisconnectPreservesOtherSettings(t *testing.T) {
	path := filepath.Join(t.TempDir(), "settings.json")
	current := []byte(`{"integrations":[{"id":"github","variantId":"default","providers":["codex"]},{"id":"linear","variantId":"read-only"}],"integrations_proxy_token":"fixture","future_setting":42}`)
	if err := os.WriteFile(path, current, 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := DisconnectCandidateIntegration(path, current, "github", func(_, _ []byte) error { return os.ErrPermission }); err == nil {
		t.Fatal("disconnected despite rejected provider effects")
	}
	saved, err := os.ReadFile(path)
	if err != nil || string(saved) != string(current) {
		t.Fatal("rejected disconnection changed settings")
	}
	public, err := DisconnectCandidateIntegration(path, current, "github", func(_, _ []byte) error { return nil })
	if err != nil {
		t.Fatal(err)
	}
	saved, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	items, err := ReadIntegrationSettings(saved)
	if err != nil || len(items) != 1 || items[0].ID != "linear" {
		t.Fatal("disconnection removed the wrong integration settings")
	}
	var doc map[string]json.RawMessage
	if err := json.Unmarshal(saved, &doc); err != nil || string(doc["future_setting"]) != "42" || string(doc["integrations_proxy_token"]) != `"fixture"` {
		t.Fatal("disconnection changed unrelated settings")
	}
	var publicFields map[string]json.RawMessage
	if err := json.Unmarshal(public, &publicFields); err != nil || publicFields["integrations_proxy_token"] != nil {
		t.Fatal("disconnection published private settings")
	}
}

func TestCandidateInferenceAndRouteSettings(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	store := NewFileOnlySecretStore(root)
	current := []byte(`{"future_setting":42,"integrations_proxy_token":"private"}`)
	save := func(proposed string) (json.RawMessage, error) {
		return SaveCandidateSettings(t.Context(), path, current, []byte(proposed), nil, store)
	}
	if _, err := save(`{"sandbox_default_enabled":true,"inference":{"typeSafe":{"apiKey":"rejected"}}}`); err == nil {
		t.Fatal("unsupported change accepted")
	}
	if _, ok := store.Read(t.Context(), "inference.typesafe"); ok {
		t.Fatal("failed validation wrote credential")
	}
	view, err := save(`{"inference":{"typeSafe":{"apiKey":"synthetic"}},"eval":{"backend":"cloudflare","cloudflareApiToken":"fixture-token","cloudflareAccountId":"account"},"route_classes":{"demanding":{"model":"large"}},"provider_route_classes":{"openCode2":{"routine":{"provider":"amp"}}}}`)
	if err != nil {
		t.Fatal(err)
	}
	current, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	for _, data := range [][]byte{view, current} {
		var doc struct {
			Inference map[string]InferenceProviderSettings
			Classes   map[string]RouteTarget            `json:"route_classes"`
			Providers map[string]map[string]RouteTarget `json:"provider_route_classes"`
		}
		if json.Unmarshal(data, &doc) != nil || !doc.Inference["typeSafe"].CredentialConfigured || !doc.Inference["cloudflare"].CredentialConfigured || doc.Classes["hard"].Provider != "codex" || doc.Providers["openCode"]["easy"].Provider != "amp" {
			t.Fatal("incorrect normalized settings")
		}
		for _, s := range []string{"synthetic", "fixture-token", "apiKey", "cloudflareApiToken"} {
			if strings.Contains(string(data), s) {
				t.Fatal("staged credential persisted or broadcast")
			}
		}
	}
	if strings.Contains(string(view), "private") || !strings.Contains(string(current), "future_setting") {
		t.Fatal("private field handling")
	}
	reopened := NewFileOnlySecretStore(root)
	cfg, err := ResolveEvaluation(t.Context(), current, nil, reopened)
	if err != nil || cfg.Account != "account" || cfg.Credential != "fixture-token" {
		t.Fatal("could not resolve saved provider")
	}
	if _, err = save(`{"inference":{"typeSafe":{"apiKey":" "}}}`); err != nil {
		t.Fatal(err)
	}
	if _, ok := reopened.Read(t.Context(), "inference.typesafe"); ok {
		t.Fatal("cleared credential remained")
	}
}
