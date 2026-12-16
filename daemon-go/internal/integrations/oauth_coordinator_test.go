package integrations

import (
	"context"
	"errors"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestOAuthCoordinatorPersistsAndPublishesOnce(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	secrets := storage.NewFileOnlySecretStore(root)
	owner, err := storage.OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, storage.PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, []byte(`{"integrations":[{"id":"linear","variantId":"read-only","auth":"needsAuth"}]}`), nil); err != nil {
		t.Fatal(err)
	}
	manager := &CredentialManager{Store: secrets}
	started := make(chan struct{})
	release := make(chan struct{})
	notifications := make(chan []byte, 2)
	var attempts atomic.Int32
	coordinator, err := NewOAuthCoordinator(ctx, func(ctx context.Context, id string) ([]byte, error) {
		attempts.Add(1)
		close(started)
		select {
		case <-release:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		return []byte(`{"kind":"oAuth","client_id":"synthetic-client","access_token":"synthetic-token","token_endpoint":"https://example.invalid"}`), nil
	}, func(ctx context.Context, id string, credential []byte) error {
		return owner.CompleteIntegrationAuth(id, func() error { return manager.StoreOAuth(ctx, id, credential) })
	}, func() { notifications <- owner.Get() }, func(string, error) { t.Error("unexpected OAuth failure") })
	if err != nil {
		t.Fatal(err)
	}
	defer coordinator.Close()
	if err = coordinator.Begin("linear"); err != nil {
		t.Fatal(err)
	}
	<-started
	if err = coordinator.Begin("linear"); err != nil {
		t.Fatal(err)
	}
	close(release)
	select {
	case snapshot := <-notifications:
		if strings.Contains(string(snapshot), "synthetic-token") || !strings.Contains(string(snapshot), `"auth":"connected"`) {
			t.Fatal("authorization notification invalid")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("authorization completion timed out")
	}
	if attempts.Load() != 1 {
		t.Fatal("duplicate OAuth attempt started")
	}
	token, err := manager.AccessToken(ctx, "linear")
	if err != nil || token == nil || *token != "synthetic-token" {
		t.Fatal("authorization credential not persisted")
	}
	target, scope, err := CatalogAuthorizationTarget(owner.Get(), "linear")
	if err != nil || target != "https://mcp.linear.app/mcp/readonly" || scope == nil || *scope != "read" {
		t.Fatal("authorization selected wrong variant")
	}
}

func TestOAuthCoordinatorFailureNotifiesAndShutdownCancels(t *testing.T) {
	notifications := make(chan struct{}, 2)
	reported := make(chan struct{}, 2)
	coordinator, err := NewOAuthCoordinator(context.Background(), func(context.Context, string) ([]byte, error) { return nil, errors.New("synthetic failure") }, func(context.Context, string, []byte) error { t.Error("failed authorization committed"); return nil }, func() { notifications <- struct{}{} }, func(string, error) { reported <- struct{}{} })
	if err != nil {
		t.Fatal(err)
	}
	if err = coordinator.Begin("unknown"); err != nil {
		t.Fatal(err)
	}
	select {
	case <-notifications:
	case <-time.After(5 * time.Second):
		t.Fatal("failure notification missing")
	}
	select {
	case <-reported:
	default:
		t.Fatal("failure not reported")
	}
	coordinator.Close()
	started := make(chan struct{})
	committed := atomic.Bool{}
	notified := atomic.Bool{}
	stopped, err := NewOAuthCoordinator(context.Background(), func(ctx context.Context, _ string) ([]byte, error) {
		close(started)
		<-ctx.Done()
		return nil, ctx.Err()
	}, func(context.Context, string, []byte) error { committed.Store(true); return nil }, func() { notified.Store(true) }, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = stopped.Begin("linear"); err != nil {
		t.Fatal(err)
	}
	<-started
	stopped.Close()
	if committed.Load() || notified.Load() {
		t.Fatal("cancelled authorization published")
	}
	if err = stopped.Begin("linear"); err == nil {
		t.Fatal("stopped owner accepted work")
	}
}

func TestCatalogAuthorizationTargetFallsBackToDefault(t *testing.T) {
	target, scope, err := CatalogAuthorizationTarget([]byte(`{"integrations":[{"id":"linear","variantId":"unknown"}]}`), "linear")
	if err != nil || target != "https://mcp.linear.app/mcp" || scope != nil {
		t.Fatal("catalog default variant differs")
	}
	if _, _, err = CatalogAuthorizationTarget([]byte(`{}`), "unknown"); err == nil {
		t.Fatal("unknown catalog accepted")
	}
}
