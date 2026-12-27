package backend

import (
	"encoding/json"
	"maps"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCodexRefreshWindow(t *testing.T) {
	b, _, _ := nativeSessionFixture(t)
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	ctx := t.Context()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	b.Sessions = live
	row, cols, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	next := maps.Clone(row)
	next["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"thread"}`)
	if err := live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: row, Candidate: next, Columns: cols}}); err != nil {
		t.Fatal(err)
	}
	req := transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"refreshSessionHistory","windowed":true}`)}
	if _, err := b.Handle(ctx, req, fixtureID); err == nil {
		t.Fatal("agent refresh allowed")
	}
	legacy := req
	legacy.Command = json.RawMessage(`{"type":"refreshSessionHistory"}`)
	var oldReply struct {
		Payload struct{ History nativeHistory }
	}
	data, err := b.Handle(ctx, legacy, "")
	if err != nil || json.Unmarshal(data, &oldReply) != nil || len(oldReply.Payload.History.Turns) != 3 {
		t.Fatalf("legacy read: %s %v", data, err)
	}
	// Force a recency update to race the refresh between capture and the provider read.
	read := b.ReadSettings
	b.ReadSettings = func() ([]byte, error) {
		current, columns, err := live.BeginSessionUpdate(ctx, fixtureID)
		if err != nil {
			return nil, err
		}
		changed := maps.Clone(current)
		changed["updated_at"] = json.RawMessage("7")
		columns.UpdatedAt = 7
		if err = live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: current, Candidate: changed, Columns: columns}}); err != nil {
			return nil, err
		}
		return read()
	}
	data, err = b.Handle(ctx, req, "")
	if err != nil || json.Unmarshal(data, &oldReply) != nil || len(oldReply.Payload.History.Turns) != 0 {
		t.Fatalf("stale provider read: %s %v", data, err)
	}
	b.ReadSettings = read
	got, err := b.Handle(ctx, req, "")
	if err != nil || string(got) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("append: %s %v", got, err)
	}
	got, err = b.Handle(ctx, req, "")
	if err != nil {
		t.Fatal(err)
	}
	var reply struct {
		Payload struct {
			Type    string
			History nativeHistory
		}
	}
	if json.Unmarshal(got, &reply) != nil || reply.Payload.Type != "providerSessionHistory" || len(reply.Payload.History.Turns) != 0 {
		t.Fatal("duplicate refresh")
	}
	reloaded, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	saved, err := reloaded.Hydrate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	var persisted []nativeMessage
	if json.Unmarshal(saved["messages"], &persisted) != nil || len(persisted) < 2 || persisted[len(persisted)-1].Content != "reply" {
		t.Fatal("provider suffix was not persisted")
	}
	var turns []nativeTurn
	if json.Unmarshal(saved["turns"], &turns) != nil || len(turns) != 2 || turns[1].Status != "failed" || string(saved["last_reply_at"]) != "14" {
		t.Fatalf("bad persisted turns: %s, last reply: %s", saved["turns"], saved["last_reply_at"])
	}
}

func TestCodexRefreshBeyondPreview(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	binary := filepath.Join(root, "codex")
	for _, limit := range []int{0, 100} {
		h, err := b.loadCodexSession(t.Context(), binary, "long", limit)
		if err != nil {
			t.Fatal(err)
		}
		count := 105
		if limit != 0 {
			count = limit
		}
		if len(h.Turns) != 105 || len(h.Messages) != 2*count || h.Messages[0].Created != uint64(105-count) {
			t.Fatalf("limit %d: %d turns, %d messages", limit, len(h.Turns), len(h.Messages))
		}
	}
}
