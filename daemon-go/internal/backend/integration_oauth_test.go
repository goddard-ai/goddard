package backend

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestIntegrationOAuthCommandsPublishPendingAndCompletion(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	secrets := storage.NewFileOnlySecretStore(root)
	owner, err := storage.OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, storage.PartialDaemonSettingsCodec{}, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	first, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(first)
	second, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(second)
	credentials := &integrations.CredentialManager{Store: secrets}
	started := make(chan struct{})
	release := make(chan struct{})
	failures := make(chan error, 1)
	coordinator, err := integrations.NewOAuthCoordinator(ctx, func(ctx context.Context, id string) ([]byte, error) {
		close(started)
		select {
		case <-release:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		return []byte(`{"kind":"oAuth","client_id":"synthetic","access_token":"synthetic-secret","token_endpoint":"https://example.invalid"}`), nil
	}, func(ctx context.Context, id string, raw []byte) error {
		return owner.CompleteIntegrationAuth(id, func() error { return credentials.StoreOAuth(ctx, id, raw) })
	}, func() { _ = hub.BroadcastSettingsChanged(owner.Get(), nil) }, func(_ string, err error) { failures <- err })
	if err != nil {
		t.Fatal(err)
	}
	defer coordinator.Close()
	syncs := 0
	backend := &PartialSettingsBackend{Owner: owner, Hub: hub, ValidateIntegrationDisconnect: func(string, []byte, []byte) error { return nil }, ValidateIntegrationProviders: func(string, []byte, []byte) error { return nil }, StoreIntegrationAPIKey: credentials.StoreAPIKey, SyncProviderFiles: func([]byte) error { syncs++; return nil }, BeginIntegrationOAuth: coordinator.Begin}
	request := transport.Request{Command: json.RawMessage(`{"type":"connectIntegration","id":"linear","variantId":"read-only","providers":["claude"]}`)}
	response, err := backend.Handle(ctx, request, "")
	if err != nil || !strings.Contains(string(response), `"ack"`) {
		t.Fatal("OAuth connect failed")
	}
	<-started
	for _, sub := range []*transport.Subscription{first, second} {
		select {
		case msg := <-sub.Messages:
			if msg.Type != "settingsChanged" || !strings.Contains(string(msg.Settings), `"auth":"needsAuth"`) {
				t.Fatal("pending state not published")
			}
		case <-time.After(5 * time.Second):
			t.Fatal("pending notification missing")
		}
	}
	if syncs != 1 {
		t.Fatal("provider files not synchronized")
	}
	if _, err = backend.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"startIntegrationAuth","id":"linear"}`)}, ""); err != nil {
		t.Fatal("duplicate auth start rejected")
	}
	close(release)
	for _, sub := range []*transport.Subscription{first, second} {
		select {
		case msg := <-sub.Messages:
			if msg.Type != "settingsChanged" || !strings.Contains(string(msg.Settings), `"auth":"connected"`) || strings.Contains(string(msg.Settings), "synthetic-secret") {
				t.Fatal("completed state or credential isolation invalid")
			}
		case <-time.After(5 * time.Second):
			t.Fatal("completion notification missing")
		}
	}
	if token, err := credentials.AccessToken(ctx, "linear"); err != nil || token == nil || *token != "synthetic-secret" {
		t.Fatal("OAuth credential not stored")
	}
	select {
	case <-failures:
		t.Fatal("unexpected authorization error")
	default:
	}
	if _, err = backend.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"startIntegrationAuth","id":"linear"}`)}, "agent"); err == nil {
		t.Fatal("agent auth request accepted")
	}
}
