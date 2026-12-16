package backend

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCustomCommandBackendEnforcesAgentScope(t *testing.T) {
	root := t.TempDir()
	ctx := context.Background()
	owner, err := storage.OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, storage.PartialDaemonSettingsCodec{}, storage.NewFileOnlySecretStore(root), nil)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &CustomCommandBackend{Owner: owner, Hub: hub}
	req := transport.Request{Command: json.RawMessage(`{"type":"listCustomCommands"}`)}
	const task = "00000000-0000-4000-8000-000000000007"
	if _, err = backend.Handle(ctx, req, task); err == nil {
		t.Fatal("agent without managed-role resolver accepted")
	}
	backend.Managed = func(context.Context, string) (bool, error) { return true, nil }
	if _, err = backend.Handle(ctx, req, task); err == nil || !strings.Contains(err.Error(), "Boss roles") {
		t.Fatal("managed agent accepted")
	}
	backend.Managed = func(context.Context, string) (bool, error) { return false, nil }
	if err = owner.Replace(ctx, []byte(`{"agent_settings_enabled":false}`), nil); err != nil {
		t.Fatal(err)
	}
	if _, err = backend.Handle(ctx, req, task); err == nil || !strings.Contains(err.Error(), "disabled") {
		t.Fatal("disabled agent accepted")
	}
	if _, err = backend.Handle(ctx, req, ""); err != nil {
		t.Fatal("user was incorrectly gated")
	}
}
