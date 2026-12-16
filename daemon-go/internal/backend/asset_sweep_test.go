package backend

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAssetSweepRequiresPrimaryCredential(t *testing.T) {
	called := 0
	b := &BlobBackend{Sweep: func(context.Context) { called++ }}
	request := transport.Request{Command: json.RawMessage(`{"type":"sweepBlobs"}`)}
	if _, err := b.Handle(context.Background(), request, "agent"); err == nil || called != 0 {
		t.Fatal("agent credential could trigger cleanup")
	}
	out, err := b.Handle(context.Background(), request, "")
	if err != nil || called != 1 || string(out) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("sweep response %s, calls %d, error %v", out, called, err)
	}
}
