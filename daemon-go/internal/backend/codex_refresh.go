package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type refreshTurn struct {
	ID, Status string
	Started    bool `json:"provider_turn_started"`
}

type refreshBaseline struct {
	thread        string
	turns         []refreshTurn
	messageCount  int
	lastMessage   string
	updated       uint64
	runtimeCursor string
	generation    uint64
}

func captureRefresh(row map[string]json.RawMessage) *refreshBaseline {
	if string(row["provider"]) != `"codex"` || string(row["incognito"]) == "true" || string(row["detail_loaded"]) == "false" {
		return nil
	}
	switch string(row["status"]) {
	case `"connecting"`, `"working"`, `"waiting"`, `"background"`:
		return nil
	}
	var cursor struct {
		Provider string
		ThreadID *string
	}
	if json.Unmarshal(row["provider_cursor"], &cursor) != nil || cursor.Provider != "codex" || cursor.ThreadID == nil {
		return nil
	}
	base := &refreshBaseline{thread: *cursor.ThreadID, runtimeCursor: string(row["runtime_event_cursor"])}
	var msgs []struct {
		ID, Role string
		TurnID   string `json:"turn_id"`
	}
	if json.Unmarshal(row["turns"], &base.turns) != nil || json.Unmarshal(row["messages"], &msgs) != nil || json.Unmarshal(row["updated_at"], &base.updated) != nil {
		return nil
	}
	if raw := row["history_generation"]; raw != nil && json.Unmarshal(raw, &base.generation) != nil {
		return nil
	}
	started := false
	for _, t := range base.turns {
		if t.Status == "running" {
			return nil
		}
		started = started || t.Started
	}
	base.messageCount = len(msgs)
	if len(msgs) > 0 {
		base.lastMessage = msgs[len(msgs)-1].ID
		present := func(k string) bool { return len(row[k]) != 0 && string(row[k]) != "null" }
		if !started && !present("thread_goal") && present("friend_peer_id") && len(base.turns) > 0 && base.turns[0].Status == "completed" && msgs[0].Role == "assistant" && msgs[0].TurnID == base.turns[0].ID {
			return nil
		}
	}
	return base
}

func refreshReply(h nativeHistory) (json.RawMessage, error) {
	if h.Messages == nil {
		h.Messages = []nativeMessage{}
	}
	if h.Turns == nil {
		h.Turns = []nativeTurn{}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerSessionHistory", "history": h, "resolvedCwd": nil}})
}

func (b *FixtureProviderProbeBackend) refreshHistory(ctx context.Context, req transport.Request) (json.RawMessage, error) {
	fields, err := exactObject(req.Command, "type", "windowed")
	if err != nil {
		return nil, err
	}
	var windowed bool
	if raw := fields["windowed"]; raw != nil && (string(raw) == "null" || json.Unmarshal(raw, &windowed) != nil) {
		return nil, errors.New("invalid refresh window")
	}
	if b.Sessions == nil {
		return nil, errors.New("session store unavailable")
	}
	row, _, err := b.Sessions.BeginSessionUpdate(ctx, req.SessionID)
	if err != nil {
		return nil, err
	}
	baseline := captureRefresh(row)
	if baseline == nil {
		return refreshReply(nativeHistory{})
	}
	settings, err := b.ReadSettings()
	if err != nil {
		return nil, err
	}
	var config struct {
		Overrides map[string]*string `json:"provider_binary_overrides"`
	}
	if err = json.Unmarshal(settings, &config); err != nil {
		return nil, err
	}
	binary, err := b.ResolveProviderBinary(ctx, "codex", config.Overrides["codex"])
	if err != nil {
		return nil, err
	}
	history, err := b.loadCodexSession(ctx, binary, baseline.thread, 0)
	if err != nil {
		return nil, err
	}

	// Never hold session locks during the provider call. Re-read the row so
	// unrelated title changes survive and a racing prompt invalidates the read.
	current, columns, err := b.Sessions.BeginSessionUpdate(ctx, req.SessionID)
	if errors.Is(err, sql.ErrNoRows) {
		return refreshReply(nativeHistory{})
	}
	if err != nil {
		return nil, err
	}
	if !reflect.DeepEqual(baseline, captureRefresh(current)) {
		return refreshReply(nativeHistory{})
	}
	if windowed || b.Hub.TaskViewsEnabled(transport.SubscriptionFromContext(ctx)) {
		change, err := baseline.appendHistory(current, columns, history)
		if err != nil {
			return nil, err
		}
		if change != nil {
			if err = b.Sessions.ApplySessionUpdates(ctx, []storage.LiveSessionChange{*change}); err != nil {
				return nil, err
			}
			if windowed {
				return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
			}
		}
	}
	if windowed {
		return refreshReply(nativeHistory{})
	}
	return refreshReply(history)
}

func (base *refreshBaseline) appendHistory(current map[string]json.RawMessage, columns storage.SessionColumns, h nativeHistory) (*storage.LiveSessionChange, error) {
	known := 0
	for _, t := range base.turns {
		if t.Started {
			known++
		}
	}
	if known >= len(h.Turns) || h.Turns[known].End == nil {
		return nil, nil
	}
	var turns, msgs []json.RawMessage
	if err := json.Unmarshal(current["turns"], &turns); err != nil {
		return nil, err
	}
	if err := json.Unmarshal(current["messages"], &msgs); err != nil {
		return nil, err
	}
	added := map[string]bool{}
	for _, t := range h.Turns[known:] {
		if t.End == nil {
			break
		}
		added[t.ID] = true
		t.Number = len(turns) + 1
		raw, err := json.Marshal(t)
		if err != nil {
			return nil, err
		}
		turns = append(turns, raw)
		columns.UpdatedAt = max(columns.UpdatedAt, *t.End)
	}
	for _, m := range h.Messages {
		if m.TurnID == nil || !added[*m.TurnID] {
			continue
		}
		raw, err := json.Marshal(m)
		if err != nil {
			return nil, err
		}
		msgs = append(msgs, raw)
	}
	next := maps.Clone(current)
	columns.LastReplyAt = &columns.UpdatedAt
	for k, v := range map[string]any{"turns": turns, "messages": msgs, "updated_at": columns.UpdatedAt, "last_reply_at": columns.UpdatedAt} {
		raw, err := json.Marshal(v)
		if err != nil {
			return nil, err
		}
		next[k] = raw
	}
	return &storage.LiveSessionChange{Expected: current, Candidate: next, Columns: columns}, nil
}
