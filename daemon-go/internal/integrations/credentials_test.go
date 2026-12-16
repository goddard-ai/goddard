package integrations

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestIntegrationCredentialReadRefreshAndPersistence(t *testing.T) {
	ctx := context.Background()
	store := storage.NewFileOnlySecretStore(t.TempDir())
	var requests atomic.Int32
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests.Add(1)
		if r.Method != "POST" || r.ParseForm() != nil || r.Form.Get("grant_type") != "refresh_token" || r.Form.Get("refresh_token") != "synthetic-refresh" || r.Form.Get("client_id") != "synthetic-client" || r.Form.Get("client_secret") != "synthetic-client-secret" {
			t.Error("invalid refresh request")
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = fmt.Fprint(w, `{"access_token":"synthetic-new","expires_in":3600}`)
	}))
	defer endpoint.Close()
	manager := &CredentialManager{Store: store, Now: func() time.Time { return time.Unix(1000, 0) }}
	if token, err := manager.AccessToken(ctx, "missing"); err != nil || token != nil {
		t.Fatal("missing credential did not return nil")
	}
	if err := store.Store(ctx, "api", `{"kind":"apiKey","key":"synthetic-api"}`); err != nil {
		t.Fatal(err)
	}
	token, err := manager.AccessToken(ctx, "api")
	if err != nil || token == nil || *token != "synthetic-api" {
		t.Fatal("API credential not read")
	}
	raw := fmt.Sprintf(`{"kind":"oAuth","client_id":"synthetic-client","client_secret":"synthetic-client-secret","access_token":"synthetic-old","refresh_token":"synthetic-refresh","expires_at":1030,"token_endpoint":%q}`, endpoint.URL)
	if err = store.Store(ctx, "oauth", raw); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			token, err := manager.AccessToken(ctx, "oauth")
			if err != nil || token == nil || *token != "synthetic-new" {
				t.Error("refresh failed")
			}
		}()
	}
	wg.Wait()
	if requests.Load() != 1 {
		t.Fatal("concurrent requests refreshed repeatedly")
	}
	saved, ok := store.Read(ctx, "oauth")
	if !ok {
		t.Fatal("refreshed credential missing")
	}
	var value struct {
		Access  string `json:"access_token"`
		Refresh string `json:"refresh_token"`
		Expires int64  `json:"expires_at"`
		Kind    string `json:"kind"`
	}
	if json.Unmarshal([]byte(saved), &value) != nil || value.Access != "synthetic-new" || value.Refresh != "synthetic-refresh" || value.Expires != 4600 || value.Kind != "oAuth" {
		t.Fatal("refreshed credential persisted incorrectly")
	}
}

func TestIntegrationCredentialFailureDoesNotLeakOrOverwrite(t *testing.T) {
	ctx := context.Background()
	store := storage.NewFileOnlySecretStore(t.TempDir())
	var targetCalled atomic.Bool
	target := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { targetCalled.Store(true) }))
	defer target.Close()
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target.URL, http.StatusTemporaryRedirect)
	}))
	defer endpoint.Close()
	raw := fmt.Sprintf(`{"kind":"oAuth","client_id":"synthetic-client","access_token":"synthetic-old","refresh_token":"synthetic-refresh","expires_at":1,"token_endpoint":%q}`, endpoint.URL)
	if err := store.Store(ctx, "oauth", raw); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: store, Now: func() time.Time { return time.Unix(100, 0) }}
	_, err := manager.AccessToken(ctx, "oauth")
	if err == nil || strings.Contains(err.Error(), "synthetic") || targetCalled.Load() {
		t.Fatal("refresh failure leaked credentials or followed redirect")
	}
	saved, ok := store.Read(ctx, "oauth")
	if !ok || saved != raw {
		t.Fatal("failed refresh overwrote credential")
	}
	for _, invalid := range []string{`null`, `{"kind":"apiKey"}`, `{"kind":"oauth","access_token":"synthetic"}`, `{"kind":"apiKey","key":"a","key":"b"}`, `{"kind":"oAuth","client_id":"c","access_token":null,"token_endpoint":"u"}`} {
		if err := store.Store(ctx, "invalid", invalid); err != nil {
			t.Fatal(err)
		}
		if _, err := manager.AccessToken(ctx, "invalid"); err == nil || strings.Contains(err.Error(), "synthetic") {
			t.Fatal("invalid credential accepted or leaked")
		}
	}
	if err := store.Store(ctx, "expired", `{"kind":"oAuth","client_id":"c","access_token":"synthetic","expires_at":1,"token_endpoint":"https://example.invalid"}`); err != nil {
		t.Fatal(err)
	}
	token, err := manager.AccessToken(ctx, "expired")
	if err != nil || token != nil {
		t.Fatal("expired credential without refresh token was returned")
	}
}

type failingCredentialStore struct{ *storage.SecretStore }

func (s failingCredentialStore) Store(context.Context, string, string) error {
	return fmt.Errorf("synthetic persistence failure")
}

func TestIntegrationRefreshRequiresCredentialPersistence(t *testing.T) {
	ctx := context.Background()
	base := storage.NewFileOnlySecretStore(t.TempDir())
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = fmt.Fprint(w, `{"access_token":"synthetic-new","refresh_token":"synthetic-rotated"}`)
	}))
	defer endpoint.Close()
	raw := fmt.Sprintf(`{"kind":"oAuth","client_id":"synthetic","access_token":"synthetic-old","refresh_token":"synthetic-refresh","expires_at":1,"token_endpoint":%q}`, endpoint.URL)
	if err := base.Store(ctx, "oauth", raw); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: failingCredentialStore{base}, Now: func() time.Time { return time.Unix(100, 0) }}
	token, err := manager.AccessToken(ctx, "oauth")
	if err == nil || token != nil || strings.Contains(err.Error(), "synthetic") {
		t.Fatal("failed persistence returned or leaked refreshed credential")
	}
	saved, ok := base.Read(ctx, "oauth")
	if !ok || saved != raw {
		t.Fatal("failed persistence changed original credential")
	}
}

func TestIntegrationCredentialWaitHonorsCancellation(t *testing.T) {
	store := storage.NewFileOnlySecretStore(t.TempDir())
	ctx := context.Background()
	started := make(chan struct{})
	release := make(chan struct{})
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		close(started)
		select {
		case <-release:
		case <-r.Context().Done():
		}
		_, _ = fmt.Fprint(w, `{"access_token":"synthetic-new"}`)
	}))
	defer endpoint.Close()
	raw := fmt.Sprintf(`{"kind":"oAuth","client_id":"c","access_token":"synthetic-old","refresh_token":"synthetic-refresh","expires_at":1,"token_endpoint":%q}`, endpoint.URL)
	if err := store.Store(ctx, "oauth", raw); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: store, Now: func() time.Time { return time.Unix(100, 0) }}
	done := make(chan error, 1)
	go func() { _, err := manager.AccessToken(ctx, "oauth"); done <- err }()
	<-started
	cancelled, cancel := context.WithCancel(ctx)
	cancel()
	if _, err := manager.AccessToken(cancelled, "oauth"); !errors.Is(err, context.Canceled) {
		close(release)
		t.Fatal("cancelled request remained blocked")
	}
	close(release)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestIntegrationDisconnectWaitsForRefresh(t *testing.T) {
	ctx := context.Background()
	store := storage.NewFileOnlySecretStore(t.TempDir())
	started := make(chan struct{})
	release := make(chan struct{})
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		close(started)
		select {
		case <-release:
		case <-r.Context().Done():
		}
		_, _ = fmt.Fprint(w, `{"access_token":"synthetic-new"}`)
	}))
	defer endpoint.Close()
	raw := fmt.Sprintf(`{"kind":"oAuth","client_id":"c","access_token":"synthetic-old","refresh_token":"synthetic-refresh","expires_at":1,"token_endpoint":%q}`, endpoint.URL)
	if err := store.Store(ctx, "github", raw); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: store, Now: func() time.Time { return time.Unix(100, 0) }}
	refreshDone := make(chan error, 1)
	go func() { _, err := manager.AccessToken(ctx, "github"); refreshDone <- err }()
	<-started
	removeDone := make(chan error, 1)
	go func() { removeDone <- manager.Remove(ctx, "github") }()
	close(release)
	if err := <-refreshDone; err != nil {
		t.Fatal(err)
	}
	if err := <-removeDone; err != nil {
		t.Fatal(err)
	}
	if _, ok := store.Read(ctx, "github"); ok {
		t.Fatal("in-flight refresh restored disconnected credential")
	}
}
