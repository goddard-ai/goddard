package backend

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestBlobBackendRejectsMalformedOrAgentRequests(t *testing.T) {
	b := &BlobBackend{Store: storage.NewBlobStore(t.TempDir())}
	for _, raw := range []string{`{"type":"storeBlob","mimeType":"image/png","bytes":"YQ"}`, `{"type":"storeBlob","mimeType":"image/png","bytes":"YQ==\n"}`, `{"type":"readBlob","reference":"waku-blob:../secret"}`} {
		if _, err := b.Handle(context.Background(), transport.Request{Command: json.RawMessage(raw)}, ""); err == nil {
			t.Fatalf("accepted %s", raw)
		}
	}
	if _, err := b.Handle(context.Background(), transport.Request{Command: json.RawMessage(`{"type":"storeBlob","mimeType":"image/png","bytes":"YQ=="}`)}, "agent"); err == nil {
		t.Fatal("agent accessed blobs")
	}
}
