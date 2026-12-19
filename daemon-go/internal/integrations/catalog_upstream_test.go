package integrations

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"regexp"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestCatalogProxyUsesSelectedEndpointAndPrivateCredential(t *testing.T) {
	store := storage.NewFileOnlySecretStore(t.TempDir())
	ctx := context.Background()
	if err := store.Store(ctx, "github", `{"kind":"apiKey","key":"synthetic-upstream"}`); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: store}
	settings := []byte(`{"integrations":[{"id":"github","variantId":"unknown","auth":"connected"}]}`)
	proxy, err := NewProxy("synthetic-master", SettingsResolver(func() []byte { return settings }, CatalogResolver(manager)))
	if err != nil {
		t.Fatal(err)
	}
	var seen atomic.Bool
	proxy.client.Transport = roundTripFunc(func(r *http.Request) (*http.Response, error) {
		seen.Store(true)
		if r.URL.String() != "https://api.githubcopilot.com/mcp/" || r.Header.Get("Authorization") != "Bearer synthetic-upstream" {
			t.Error("catalog endpoint or credential incorrect")
		}
		return &http.Response{StatusCode: 200, Header: http.Header{"Content-Type": []string{"application/json"}}, Body: io.NopCloser(strings.NewReader(`{"result":"fixture"}`)), Request: r}, nil
	})
	server := httptest.NewServer(proxy)
	defer server.Close()
	req, err := http.NewRequest("POST", server.URL+"/mcp/github", strings.NewReader("fixture"))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer synthetic-master")
	response, err := server.Client().Do(req)
	if err != nil {
		t.Fatal(err)
	}
	body, err := io.ReadAll(response.Body)
	_ = response.Body.Close()
	if err != nil || response.StatusCode != 200 || string(body) != `{"result":"fixture"}` || !seen.Load() {
		t.Fatal("catalog request failed")
	}
	resolver := CatalogResolver(manager)
	selected, err := resolver(ctx, storage.IntegrationSetting{ID: "supabase", VariantID: "read-only"})
	if err != nil || selected.URL != "https://mcp.supabase.com/mcp?read_only=true" || selected.Headers.Get("Authorization") != "" {
		t.Fatal("read-only variant or missing credential differs")
	}
	if _, err = resolver(ctx, storage.IntegrationSetting{ID: "unknown"}); err == nil {
		t.Fatal("unknown catalog entry accepted")
	}
}

func TestCatalogUpstreamsCoverEveryVisibleVariant(t *testing.T) {
	snapshots, err := CatalogSnapshots([]byte(`{}`))
	if err != nil {
		t.Fatal(err)
	}
	if len(catalogUpstreams) != len(snapshots) {
		t.Fatal("catalog upstream count differs")
	}
	validID := regexp.MustCompile("^[a-z0-9-]+$")
	seen := make(map[string]bool)
	for _, snapshot := range snapshots {
		if seen[snapshot.ID] || !validID.MatchString(snapshot.ID) {
			t.Fatalf("duplicate or invalid id %q", snapshot.ID)
		}
		seen[snapshot.ID] = true
		variants := catalogUpstreams[snapshot.ID]
		if len(variants) == 0 || len(variants) != len(snapshot.Variants) {
			t.Fatal("catalog variants differ")
		}
		for i, variant := range snapshot.Variants {
			endpoint, err := url.Parse(variants[i].URL)
			if variants[i].ID != variant.ID || err != nil || endpoint.Scheme != "https" || endpoint.Hostname() == "" {
				t.Fatal("catalog upstream variant differs")
			}
		}
	}
}
