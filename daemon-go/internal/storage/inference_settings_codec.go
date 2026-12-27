package storage

import (
	"context"
	"encoding/json"
	"strings"
)

type decodedEvalSettings struct {
	Provider string `json:"provider"`
	EvalCredentialSettings
}

func inferenceProviderKnown(name string) bool {
	for _, provider := range inferenceProviders {
		if provider.wire == name {
			return true
		}
	}
	return false
}
func optionalInferenceString(raw json.RawMessage) (*string, error) {
	if len(raw) == 0 || isSettingsNull(raw) {
		return nil, nil
	}
	var result string
	if json.Unmarshal(raw, &result) != nil {
		return nil, invalidSettings()
	}
	return &result, nil
}

func decodeInferenceSettings(rawInference, rawEval json.RawMessage) (map[string]*InferenceProviderSettings, *decodedEvalSettings, bool, error) {
	inference := make(map[string]*InferenceProviderSettings)
	staged := false
	if len(rawInference) > 0 {
		var entries map[string]json.RawMessage
		if json.Unmarshal(rawInference, &entries) != nil || entries == nil {
			return nil, nil, false, invalidSettings()
		}
		for name, raw := range entries {
			if !inferenceProviderKnown(name) {
				return nil, nil, false, invalidSettings()
			}
			fields, err := strictFields(raw, "apiKey", "credentialConfigured", "config")
			if err != nil {
				return nil, nil, false, invalidSettings()
			}
			entry := &InferenceProviderSettings{}
			entry.APIKey, err = optionalInferenceString(fields["apiKey"])
			if err != nil {
				return nil, nil, false, err
			}
			staged = staged || entry.APIKey != nil
			if value, ok := fields["credentialConfigured"]; ok {
				var configured *bool
				if json.Unmarshal(value, &configured) != nil || configured == nil {
					return nil, nil, false, invalidSettings()
				}
				entry.CredentialConfigured = *configured
			}
			if value, ok := fields["config"]; ok {
				var config map[string]json.RawMessage
				if json.Unmarshal(value, &config) != nil || config == nil {
					return nil, nil, false, invalidSettings()
				}
				entry.Config = make(map[string]string, len(config))
				for key, rawValue := range config {
					var text *string
					if json.Unmarshal(rawValue, &text) != nil || text == nil {
						return nil, nil, false, invalidSettings()
					}
					entry.Config[key] = *text
				}
			}
			inference[name] = entry
		}
	}
	if len(rawEval) == 0 || isSettingsNull(rawEval) {
		return inference, nil, staged, nil
	}
	fields, err := strictFields(rawEval, "provider", "backend", "typesafeApiKey", "vercelApiKey", "vercelTeamId", "cloudflareAccountId", "cloudflareApiToken")
	if err != nil {
		return nil, nil, false, invalidSettings()
	}
	eval := &decodedEvalSettings{Provider: "typeSafe"}
	provider, hasProvider := fields["provider"]
	alias, hasAlias := fields["backend"]
	if hasProvider && hasAlias {
		return nil, nil, false, invalidSettings()
	}
	if hasAlias {
		provider = alias
		hasProvider = true
	}
	if hasProvider {
		var value *string
		if json.Unmarshal(provider, &value) != nil || value == nil || !inferenceProviderKnown(*value) {
			return nil, nil, false, invalidSettings()
		}
		eval.Provider = *value
	}
	for _, field := range []struct {
		name   string
		target **string
	}{
		{"typesafeApiKey", &eval.TypeSafeAPIKey}, {"vercelApiKey", &eval.VercelAPIKey}, {"vercelTeamId", &eval.VercelTeamID}, {"cloudflareAccountId", &eval.CloudflareAccountID}, {"cloudflareApiToken", &eval.CloudflareAPIToken},
	} {
		*field.target, err = optionalInferenceString(fields[field.name])
		if err != nil {
			return nil, nil, false, err
		}
		staged = staged || *field.target != nil
	}
	return inference, eval, staged, nil
}

// AbsorbInferenceSettingsDocument validates every currently supported setting
// before moving credentials. Callers must serialize the entire update and
// persist only the returned document; it must not be wired to unvalidated data.
func (c PartialDaemonSettingsCodec) AbsorbInferenceSettingsDocument(ctx context.Context, raw []byte, secrets InferenceCredentialStore, failed func(string)) ([]byte, bool, error) {
	normalized, rewritten, err := c.decode(raw, true)
	if err != nil {
		return nil, false, err
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(normalized, &doc) != nil || doc == nil {
		return nil, false, invalidSettings()
	}
	inference, eval, _, err := decodeInferenceSettings(doc["inference"], doc["eval"])
	if err != nil {
		return nil, false, err
	}
	var legacy *EvalCredentialSettings
	if eval != nil {
		legacy = &eval.EvalCredentialSettings
	}
	changed, err := AbsorbInferenceCredentials(ctx, inference, legacy, secrets, failed)
	if err != nil {
		return nil, false, err
	}
	if len(inference) > 0 {
		doc["inference"] = settingsRaw(inference)
	} else {
		delete(doc, "inference")
	}
	if eval != nil {
		doc["eval"] = settingsRaw(eval)
	} else {
		delete(doc, "eval")
	}
	safe, err := json.Marshal(doc)
	if err != nil {
		return nil, false, invalidSettings()
	}
	return safe, rewritten || changed, nil
}

// EvaluationConfig is resolved per request. Never serialize it into the
// settings document or decision log.
type EvaluationConfig struct {
	Provider   string
	Credential string
	Team       string
	Account    string
}

// ResolveEvaluation hydrates only the selected provider. A connection probe
// can stage unsaved settings without changing the persisted selection.
func ResolveEvaluation(ctx context.Context, raw, staged json.RawMessage, secrets InferenceCredentialStore) (EvaluationConfig, error) {
	var doc map[string]json.RawMessage
	if json.Unmarshal(raw, &doc) != nil {
		return EvaluationConfig{}, invalidSettings()
	}
	pick := doc["eval"]
	if staged != nil {
		pick = staged
	}
	inference, eval, _, err := decodeInferenceSettings(doc["inference"], pick)
	if err != nil || eval == nil {
		return EvaluationConfig{}, err
	}
	cfg := EvaluationConfig{Provider: eval.Provider}
	config := func(field *string, key string) string {
		if field != nil {
			return *field
		}
		if entry := inference[cfg.Provider]; entry != nil && strings.TrimSpace(entry.Config[key]) != "" {
			return entry.Config[key]
		}
		return ""
	}
	var credential *string
	switch cfg.Provider {
	case "typeSafe":
		credential = eval.TypeSafeAPIKey
	case "vercelGateway":
		credential = eval.VercelAPIKey
		cfg.Team = config(eval.VercelTeamID, "team_id")
	case "cloudflare":
		credential = eval.CloudflareAPIToken
		cfg.Account = config(eval.CloudflareAccountID, "account_id")
	case "openRouter":
		return cfg, nil
	}
	if credential == nil || strings.TrimSpace(*credential) == "" {
		credential, err = ReadInferenceCredential(ctx, secrets, cfg.Provider)
		if err != nil {
			return EvaluationConfig{}, err
		}
	}
	if credential != nil {
		cfg.Credential = *credential
	}
	return cfg, nil
}
