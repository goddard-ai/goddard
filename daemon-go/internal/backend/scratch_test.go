package backend

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestScratchBackendUsesCredentialOwner(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000011"
	const other = "00000000-0000-4000-8000-000000000012"
	live := storage.NewLiveSessions(nil)
	for _, id := range []string{task, other} {
		if err := live.Put(map[string]json.RawMessage{"id": json.RawMessage(`"` + id + `"`)}); err != nil {
			t.Fatal(err)
		}
	}
	root := t.TempDir()
	b := &ScratchBackend{Store: storage.NewScratchStore(root, live)}
	request := transport.Request{SessionID: other, Command: json.RawMessage(`{"type":"agentScratch","operation":{"type":"get","name":"cache"}}`)}
	out, err := b.Handle(context.Background(), request, task)
	if err != nil {
		t.Fatal(err)
	}
	var response struct {
		Payload struct {
			Path    string                 `json:"path"`
			Entries []storage.ScratchEntry `json:"entries"`
		} `json:"payload"`
	}
	if err = json.Unmarshal(out, &response); err != nil || response.Payload.Path != filepath.Join(root, "scratch", task, "cache") || response.Payload.Entries == nil {
		t.Fatalf("scope: %s %v", out, err)
	}
	request.SessionID = nilTask
	if _, err = b.Handle(context.Background(), request, ""); err == nil {
		t.Fatal("unscoped scratch accepted")
	}
	request.Command = json.RawMessage(`{"type":"workspace","operation":{"type":"reclaimTaskScratch","session_id":"` + task + `"}}`)
	if _, err = b.Handle(context.Background(), request, task); err == nil {
		t.Fatal("agent credential could reclaim scratch")
	}

}
