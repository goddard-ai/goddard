package integrations

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type VariantInfo struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}
type Snapshot struct {
	ID         string                      `json:"id"`
	Name       string                      `json:"name"`
	Summary    string                      `json:"summary"`
	Auth       string                      `json:"auth"`
	Variants   []VariantInfo               `json:"variants"`
	Configured *storage.IntegrationSetting `json:"configured,omitempty"`
}

// CatalogSnapshots returns the bundled catalog in Rust order, joining the first
// matching persisted selection. It intentionally excludes upstream URLs and
// credentials from the client-visible response.
func CatalogSnapshots(snapshot []byte) ([]Snapshot, error) {
	var settings *struct {
		Integrations []storage.IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(snapshot, &settings) != nil || settings == nil {
		return nil, errors.New("invalid integration settings")
	}
	defaultVariant := func() []VariantInfo { return []VariantInfo{{ID: "default", Label: "Default"}} }
	result := []Snapshot{
		{ID: "linear", Name: "Linear", Summary: "Issues, projects, and comments", Auth: "oauth", Variants: []VariantInfo{{"read-write", "Read & write"}, {"read-only", "Read-only"}}},
		{ID: "github", Name: "GitHub", Summary: "Repositories, issues, pull requests, and code search", Auth: "oauthOrApiKey", Variants: defaultVariant()},
		{ID: "clickup", Name: "ClickUp", Summary: "Tasks, Docs, workspace search, and Chat", Auth: "oauth", Variants: defaultVariant()},
		{ID: "notion", Name: "Notion", Summary: "Search, read, and edit pages and databases", Auth: "oauth", Variants: defaultVariant()},
		{ID: "sentry", Name: "Sentry", Summary: "Issues, traces, and release health", Auth: "oauth", Variants: defaultVariant()},
		{ID: "figma", Name: "Figma", Summary: "Design context, components, and code Connect", Auth: "oauth", Variants: defaultVariant()},
		{ID: "stripe", Name: "Stripe", Summary: "Payments, customers, and subscription data", Auth: "oauthOrApiKey", Variants: defaultVariant()},
		{ID: "supabase", Name: "Supabase", Summary: "Projects, tables, edge functions, and logs", Auth: "oauthOrApiKey", Variants: []VariantInfo{{"default", "Read & write"}, {"read-only", "Read-only"}}},
		{ID: "vercel", Name: "Vercel", Summary: "Projects, deployments, and logs", Auth: "oauth", Variants: defaultVariant()},
		{ID: "atlassian", Name: "Atlassian", Summary: "Jira, Confluence, and Compass via Rovo", Auth: "oauth", Variants: defaultVariant()},
		{ID: "monday", Name: "monday.com", Summary: "Boards, items, and updates", Auth: "oauthOrApiKey", Variants: defaultVariant()},
	}
	for i := range result {
		for _, item := range settings.Integrations {
			if item.ID == result[i].ID {
				copy := item
				result[i].Configured = &copy
				break
			}
		}
	}
	return result, nil
}
