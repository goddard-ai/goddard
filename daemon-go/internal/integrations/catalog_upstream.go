package integrations

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type catalogVariant struct{ ID, URL string }

var catalogUpstreams = map[string][]catalogVariant{
	"linear":    {{"read-write", "https://mcp.linear.app/mcp"}, {"read-only", "https://mcp.linear.app/mcp/readonly"}},
	"github":    {{"default", "https://api.githubcopilot.com/mcp/"}},
	"clickup":   {{"default", "https://mcp.clickup.com/mcp"}},
	"notion":    {{"default", "https://mcp.notion.com/mcp"}},
	"sentry":    {{"default", "https://mcp.sentry.dev/mcp"}},
	"figma":     {{"default", "https://mcp.figma.com/mcp"}},
	"stripe":    {{"default", "https://mcp.stripe.com"}},
	"supabase":  {{"default", "https://mcp.supabase.com/mcp"}, {"read-only", "https://mcp.supabase.com/mcp?read_only=true"}},
	"vercel":    {{"default", "https://mcp.vercel.com"}},
	"atlassian": {{"default", "https://mcp.atlassian.com/v2/mcp"}},
	"monday":    {{"default", "https://mcp.monday.com/mcp"}},
}

// CatalogResolver supplies the selected catalog endpoint and its stored token.
// Unknown variants fall back to the first variant as in the Rust service.
func CatalogResolver(credentials *CredentialManager) func(context.Context, storage.IntegrationSetting) (*Upstream, error) {
	return func(ctx context.Context, setting storage.IntegrationSetting) (*Upstream, error) {
		variants := catalogUpstreams[setting.ID]
		if len(variants) == 0 {
			return nil, errors.New("unknown integration")
		}
		variant := variants[0]
		for _, candidate := range variants {
			if candidate.ID == setting.VariantID {
				variant = candidate
				break
			}
		}
		token, err := credentials.AccessToken(ctx, setting.ID)
		if err != nil {
			return nil, err
		}
		headers := make(http.Header)
		if token != nil {
			headers.Set("Authorization", "Bearer "+*token)
		}
		return &Upstream{URL: variant.URL, Headers: headers}, nil
	}
}

// CatalogVariantID selects a known variant or falls back to the first one.
func CatalogVariantID(id, variant string) (string, error) {
	variants := catalogUpstreams[id]
	if len(variants) == 0 {
		return "", errors.New("unknown integration")
	}
	for _, candidate := range variants {
		if candidate.ID == variant {
			return candidate.ID, nil
		}
	}
	return variants[0].ID, nil
}

// CatalogAuthorizationTarget selects the current configured variant, or the
// first catalog variant when no selection or an unknown variant is present.
func CatalogAuthorizationTarget(snapshot []byte, id string) (string, *string, error) {
	var settings *struct {
		Integrations []storage.IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(snapshot, &settings) != nil || settings == nil {
		return "", nil, errors.New("invalid integration settings")
	}
	variants := catalogUpstreams[id]
	if len(variants) == 0 {
		return "", nil, errors.New("unknown integration")
	}
	selected := variants[0]
	for _, item := range settings.Integrations {
		if item.ID == id {
			for _, variant := range variants {
				if variant.ID == item.VariantID {
					selected = variant
					break
				}
			}
			break
		}
	}
	var scope *string
	if id == "linear" && selected.ID == "read-only" {
		value := "read"
		scope = &value
	}
	return selected.URL, scope, nil
}
