package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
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

func TestAgentIngressRunsScopedScratchThroughDurableReceipt(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	backend := &ScratchBackend{Store: storage.NewScratchStore(root, live)}
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentScratch","operation":{"type":"get","name":"cache"}}`)}
	calls := 0
	execute := func(ctx context.Context, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
		calls++
		return transport.ExecuteAgentIngress(ctx, backend, fixtureID, session.SessionID, forwarded.RequestID, forwarded.Subject)
	}
	first := storage.ServeStableIngress(ctx, db, fixtureID, session, request, 1, execute)
	second := storage.ServeStableIngress(ctx, db, fixtureID, session, request, 2, execute)
	var outcome struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Path string `json:"path"`
		} `json:"result"`
	}
	if json.Unmarshal(first, &outcome) != nil || outcome.Outcome != "completed" || outcome.Result.Path != filepath.Join(root, "scratch", fixtureID, "cache") || string(first) != string(second) || calls != 1 {
		t.Fatalf("scoped ingress result: %s, calls=%d", first, calls)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000004"
	request.Subject = json.RawMessage(`{"type":"workspace","operation":{"type":"reclaimTaskScratch","session_id":"` + fixtureID + `"}}`)
	rejected := storage.ServeStableIngress(ctx, db, fixtureID, session, request, 3, execute)
	if !strings.Contains(string(rejected), `"outcome":"failed"`) || !strings.Contains(string(rejected), "agent credential") {
		t.Fatalf("non-agent command accepted: %s", rejected)
	}
	if _, err := os.Stat(filepath.Join(root, "scratch", fixtureID, "cache")); err != nil {
		t.Fatal("rejected command changed scratch", err)
	}
}
