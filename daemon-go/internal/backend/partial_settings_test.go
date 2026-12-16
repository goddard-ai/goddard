package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestPartialSettingsBackendFencesEffectsBeforeCredentialWrites(t *testing.T) {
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
	b := &PartialSettingsBackend{Owner: owner, Hub: hub}
	before := owner.Get()
	request := transport.Request{Command: json.RawMessage(`{"type":"updateSettings","settings":{"keep_awake":true,"inference":{"typeSafe":{"apiKey":"synthetic-key"}}}}`)}
	if _, err := b.Handle(ctx, request, ""); err == nil {
		t.Fatal("unsupported host effect accepted")
	}
	if !bytes.Equal(before, owner.Get()) {
		t.Fatal("rejected update changed settings")
	}
	entries, err := os.ReadDir(root)
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range entries {
		if entry.Name() != "settings.json" {
			t.Fatal("rejected update wrote credentials")
		}
	}
	request = transport.Request{Command: json.RawMessage(`{"type":"updateSettings","settings":{"mcp_servers":[{"id":"synthetic","transport":"stdio","command":"fixture"}],"inference":{"typeSafe":{"apiKey":"synthetic-key"}}}}`)}
	if _, err := b.Handle(ctx, request, ""); err == nil {
		t.Fatal("MCP configuration edit accepted without a runtime owner")
	}
	if !bytes.Equal(before, owner.Get()) {
		t.Fatal("rejected MCP edit changed settings")
	}
	entries, err = os.ReadDir(root)
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range entries {
		if entry.Name() != "settings.json" {
			t.Fatal("rejected MCP edit wrote credentials")
		}
	}
	for _, change := range []string{
		`{"type":"updateSettings","settings":{"integrations":[{"id":"x","variantId":"x"}],"inference":{"typeSafe":{"apiKey":"synthetic-key"}}}}`,
		`{"type":"updateSettings","settings":{"integrations_enabled":true}}`,
		`{"type":"updateSettings","settings":{"integrations_proxy_token":"synthetic"}}`,
	} {
		if _, err := b.Handle(ctx, transport.Request{Command: json.RawMessage(change)}, ""); err == nil {
			t.Fatal("integration effect accepted without a runtime owner")
		}
		if !bytes.Equal(before, owner.Get()) {
			t.Fatal("rejected integration edit changed settings")
		}
	}
	if _, err := b.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"getSettings"}`)}, "agent"); err == nil {
		t.Fatal("agent settings access accepted")
	}
	if _, err := b.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"updateSettings"}`)}, ""); err == nil {
		t.Fatal("missing settings accepted")
	}
	if _, err := b.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"updateSettings","settings":{"composer_drafts_experiment_enabled":false}}`)}, ""); err != nil {
		t.Fatal(err)
	}
	if FixtureDraftsEnabled(owner) {
		t.Fatal("drafts flag did not change")
	}
}
