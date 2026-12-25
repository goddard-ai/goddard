//go:build darwin || linux

package startup

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCreateBossChatReplacesMissingTask(t *testing.T) {
	ctx := context.Background()
	state, err := OpenState(ctx, t.TempDir(), nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer state.Close()
	gate, err := boss.NewPromptAuthorityGate(state.Owner)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &backend.StableRuntimeBackend{Hub: hub, Sessions: state.Live}
	raw, err := freshBossRoster()
	if err != nil {
		t.Fatal(err)
	}
	var roster map[string]json.RawMessage
	if err := json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	const missingID = "00000000-0000-4000-8000-000000000010"
	roster["sessionId"], _ = json.Marshal(missingID)
	raw, _ = json.Marshal(roster)
	if _, err := boss.SaveSnapshot(ctx, state.DB, nil, raw); err != nil {
		t.Fatal(err)
	}
	if _, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", missingID); err != nil {
		t.Fatal(err)
	}
	after, revision, err := boss.ReadSnapshot(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	var saved struct {
		SessionID string
		Personas  []json.RawMessage
	}
	if err := json.Unmarshal(after, &saved); err != nil {
		t.Fatal(err)
	}
	if saved.SessionID == "" || saved.SessionID == missingID || len(saved.Personas) != 6 {
		t.Fatalf("unexpected replacement roster: chat=%s, personas=%d", saved.SessionID, len(saved.Personas))
	}
	session, err := state.Live.Get(saved.SessionID)
	if err != nil || session == nil {
		t.Fatalf("replacement chat was not published: %v", err)
	}
	if _, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", saved.SessionID); err == nil {
		t.Fatal("an existing Boss chat was replaced")
	}
	if _, current, err := boss.ReadSnapshot(ctx, state.DB); err != nil || current != revision {
		t.Fatalf("attempt to replace an existing chat changed revision: %d, %v", current, err)
	}
}
