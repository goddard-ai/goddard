package storage

import (
	"context"
	"errors"
	"strings"
)

// InferenceProviderSettings is the provider section of Rust's daemon settings.
// APIKey is a write-only staging field and must be absorbed before publication.
type InferenceProviderSettings struct {
	APIKey               *string           `json:"apiKey,omitempty"`
	CredentialConfigured bool              `json:"credentialConfigured"`
	Config               map[string]string `json:"config,omitempty"`
}

// EvalCredentialSettings carries the legacy staging fields from EvalSettings.
// The provider selector belongs to the complete settings document.
type EvalCredentialSettings struct {
	TypeSafeAPIKey      *string `json:"typesafeApiKey,omitempty"`
	VercelAPIKey        *string `json:"vercelApiKey,omitempty"`
	VercelTeamID        *string `json:"vercelTeamId,omitempty"`
	CloudflareAccountID *string `json:"cloudflareAccountId,omitempty"`
	CloudflareAPIToken  *string `json:"cloudflareApiToken,omitempty"`
}

type InferenceCredentialStore interface {
	Read(context.Context, string) (string, bool)
	Store(context.Context, string, string) error
	Remove(context.Context, string)
}

type inferenceProvider struct{ wire, key string }

var inferenceProviders = [...]inferenceProvider{
	{"typeSafe", "inference.typesafe"},
	{"vercelGateway", "inference.vercel"},
	{"cloudflare", "inference.cloudflare"},
	{"openRouter", "inference.openrouter"},
}

// AbsorbInferenceCredentials moves submitted and legacy credentials to the
// secret store before a settings document is saved or returned. It rebuilds
// configured flags from the store, ignoring client-supplied flags. As in Rust,
// a failed secret write removes the staging field and is reported separately;
// failed receives the provider name only, never the credential or error text.
// The caller serializes settings updates and must not publish the input first.
func AbsorbInferenceCredentials(ctx context.Context, inference map[string]*InferenceProviderSettings, eval *EvalCredentialSettings, secrets InferenceCredentialStore, failed func(string)) (bool, error) {
	if secrets == nil || inference == nil {
		return false, errors.New("inference credential migration is not initialized")
	}
	allowed := make(map[string]bool, len(inferenceProviders))
	for _, p := range inferenceProviders {
		allowed[p.wire] = true
	}
	for name, entry := range inference {
		if !allowed[name] || entry == nil {
			return false, errors.New("invalid inference provider settings")
		}
	}
	changed := false
	store := func(p inferenceProvider, value string, clear bool) {
		trimmed := strings.TrimSpace(value)
		if trimmed == "" {
			if clear {
				secrets.Remove(ctx, p.key)
			}
			return
		}
		if err := secrets.Store(ctx, p.key, trimmed); err != nil && failed != nil {
			failed(p.wire)
		}
	}
	for _, p := range inferenceProviders {
		if entry := inference[p.wire]; entry != nil && entry.APIKey != nil {
			value := *entry.APIKey
			entry.APIKey = nil
			store(p, value, true)
			changed = true
		}
	}
	if eval != nil {
		for _, item := range []struct {
			p    inferenceProvider
			slot **string
		}{
			{inferenceProviders[0], &eval.TypeSafeAPIKey},
			{inferenceProviders[1], &eval.VercelAPIKey},
			{inferenceProviders[2], &eval.CloudflareAPIToken},
		} {
			if *item.slot != nil {
				value := **item.slot
				*item.slot = nil
				store(item.p, value, false)
				changed = true
			}
		}
		for _, item := range []struct {
			p    inferenceProvider
			name string
			slot **string
		}{
			{inferenceProviders[1], "team_id", &eval.VercelTeamID},
			{inferenceProviders[2], "account_id", &eval.CloudflareAccountID},
		} {
			if *item.slot == nil {
				continue
			}
			value := strings.TrimSpace(**item.slot)
			*item.slot = nil
			changed = true
			if value == "" {
				continue
			}
			entry := inference[item.p.wire]
			if entry == nil {
				entry = &InferenceProviderSettings{}
				inference[item.p.wire] = entry
			}
			if entry.Config == nil {
				entry.Config = make(map[string]string)
			}
			entry.Config[item.name] = value
		}
	}
	for _, p := range inferenceProviders {
		value, ok := secrets.Read(ctx, p.key)
		configured := ok && strings.TrimSpace(value) != ""
		if entry := inference[p.wire]; entry != nil {
			if entry.CredentialConfigured != configured {
				entry.CredentialConfigured = configured
				changed = true
			}
		} else if configured {
			inference[p.wire] = &InferenceProviderSettings{CredentialConfigured: true}
			changed = true
		}
	}
	return changed, nil
}

// ReadInferenceCredential resolves only known provider keys, never a caller-
// supplied store path. An absent or blank credential is null on the wire.
func ReadInferenceCredential(ctx context.Context, secrets InferenceCredentialStore, provider string) (*string, error) {
	for _, entry := range inferenceProviders {
		if entry.wire != provider {
			continue
		}
		if secrets == nil {
			return nil, nil
		}
		value, ok := secrets.Read(ctx, entry.key)
		if !ok || strings.TrimSpace(value) == "" {
			return nil, nil
		}
		return &value, nil
	}
	return nil, errors.New("invalid inference provider")
}
