package backend

import (
	"context"
	"errors"
	"fmt"
	"os"
	"time"
)

// Muse catalog calls use a neutral cwd so the host cannot lock a project.
func (b *FixtureProviderProbeBackend) museClient(ctx context.Context, binary string) (*sessionRPCClient, func(), error) {
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, nil, err
	}
	dir, err := os.MkdirTemp("", "waku-muse-serve-")
	if err != nil {
		return nil, nil, err
	}
	client, stop, err := startSessionRPC(ctx, binary, dir, env, "serve")
	if err != nil {
		_ = os.Remove(dir)
		return nil, nil, err
	}
	closeClient := func() { stop(); _ = os.Remove(dir) }
	err = client.call("initialize", map[string]any{
		"clientInfo":   map[string]string{"name": "waku", "title": "Goddard", "version": "0.1.0"},
		"capabilities": map[string]any{"requestedCapabilities": []string{"sessionMcp"}},
	}, &struct{}{})
	if err == nil {
		err = client.input.Encode(map[string]any{"jsonrpc": "2.0", "method": "initialized", "params": map[string]any{}})
	}
	if err != nil {
		closeClient()
		return nil, nil, err
	}
	return client, closeClient, nil
}

func museTime(raw string) uint64 {
	stamp, err := time.Parse(time.RFC3339, raw)
	if err != nil {
		return 0
	}
	return uint64(max(0, stamp.UnixMilli()))
}

func (b *FixtureProviderProbeBackend) listMuseSessions(parent context.Context, binary string, limit int) ([]nativeSessionSummary, error) {
	ctx, cancel := context.WithTimeout(parent, time.Minute)
	defer cancel()
	client, stop, err := b.museClient(ctx, binary)
	if err != nil {
		return nil, err
	}
	defer stop()
	var cursor *string
	var items []nativeSessionSummary
	for range 32 {
		var page struct {
			Sessions   []struct{ SessionID, WorkspaceRoot, CreatedAt, UpdatedAt string }
			NextCursor *string
		}
		if err := client.call("session/list", map[string]any{"cursor": cursor, "limit": min(limit, 200)}, &page); err != nil {
			return nil, err
		}
		for _, s := range page.Sessions {
			if s.SessionID == "" {
				continue
			}
			chars := []rune(s.SessionID)
			items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": "muse", "sessionId": s.SessionID}, Title: "Muse session " + string(chars[:min(8, len(chars))]), CWD: s.WorkspaceRoot, Created: museTime(s.CreatedAt), Updated: museTime(s.UpdatedAt)})
			if len(items) == limit {
				return items, nil
			}
		}
		cursor = page.NextCursor
		if cursor == nil {
			break
		}
	}
	return items, nil
}

type museItem struct {
	ItemID, Text              *string
	TurnID, Kind, DisplayText string
}

type museViewEvent struct {
	Method string
	Params struct {
		Item     museItem
		TurnID   *string
		Terminal string
	}
}

func walkMuseView(client *sessionRPCClient, id string, visit func(museViewEvent)) error {
	params := map[string]any{"sessionId": id, "direction": "forward", "limit": 1000}
	for range 32 {
		var page struct {
			NextCursor *string
			Events     []museViewEvent
		}
		if err := client.call("view/page", params, &page); err != nil {
			return err
		}
		for _, event := range page.Events {
			visit(event)
		}
		if page.NextCursor == nil {
			break
		}
		params["cursor"] = *page.NextCursor
	}
	return nil
}

func musePages(client *sessionRPCClient, id string) []museItem {
	positions := map[string]int{}
	var items []museItem
	// Read-only replay keeps pages received before a host error. Forks must
	// see the entire view before selecting a boundary.
	_ = walkMuseView(client, id, func(event museViewEvent) {
		switch event.Method {
		case "item/started", "item/updated", "item/completed":
			item := event.Params.Item
			if item.ItemID == nil {
				return
			}
			if i, ok := positions[*item.ItemID]; ok {
				items[i] = item
			} else {
				positions[*item.ItemID] = len(items)
				items = append(items, item)
			}
		}
	})
	return items
}

func (b *FixtureProviderProbeBackend) loadMuseSession(parent context.Context, binary, id string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	ctx, cancel := context.WithTimeout(parent, time.Minute)
	defer cancel()
	client, stop, err := b.museClient(ctx, binary)
	if err != nil {
		return h, err
	}
	defer stop()
	var result struct{ History struct{ Items []museItem } }
	if err := client.call("session/read", map[string]any{"sessionId": id, "excludeItems": false}, &result); err != nil {
		return h, err
	}
	items := result.History.Items
	if items == nil {
		items = musePages(client, id)
	}
	if ctx.Err() != nil {
		return h, ctx.Err()
	}
	positions := map[string]int{}
	for _, item := range items {
		if item.TurnID == "" || positions[item.TurnID] != 0 {
			continue
		}
		uid, err := runtimeUUID()
		if err != nil {
			return h, err
		}
		n := len(h.Turns) + 1
		positions[item.TurnID] = n
		h.Turns = append(h.Turns, nativeTurn{ID: uid, Number: n, Status: "completed", Started: true, End: new(uint64)})
	}
	for _, item := range items {
		text := item.DisplayText
		if item.Text != nil {
			text = *item.Text
		}
		n := positions[item.TurnID]
		if text == "" || (n > 0 && n <= len(h.Turns)-100) {
			continue
		}
		role := "user"
		if item.Kind == "agentMessage" {
			role = "assistant"
		} else if item.Kind != "userMessage" {
			continue
		}
		uid, err := runtimeUUID()
		if err != nil {
			return h, err
		}
		msg := nativeMessage{ID: uid, Role: role, Content: text, Created: uint64(time.Now().Unix())}
		if n > 0 {
			msg.TurnID = &h.Turns[n-1].ID
		}
		h.Messages = append(h.Messages, msg)
	}
	return h, nil
}

func (b *FixtureProviderProbeBackend) forkMuseSession(parent context.Context, binary, id string, count uint64) (map[string]string, error) {
	ctx, cancel := context.WithTimeout(parent, time.Minute)
	defer cancel()
	client, stop, err := b.museClient(ctx, binary)
	if err != nil {
		return nil, err
	}
	defer stop()
	var order []string
	completed := map[string]bool{}
	err = walkMuseView(client, id, func(e museViewEvent) {
		if e.Method != "turn/completed" || e.Params.TurnID == nil {
			return
		}
		key := *e.Params.TurnID
		if _, seen := completed[key]; !seen {
			order = append(order, key)
		}
		completed[key] = completed[key] || e.Params.Terminal == "completed"
	})
	if err != nil {
		return nil, err
	}
	if count > uint64(len(order)) {
		return nil, errors.New("Muse fork exceeds native turn count")
	}
	for count > 0 && !completed[order[count-1]] {
		count--
	}
	if count == 0 {
		return nil, errors.New("Muse cannot fork before the first completed turn")
	}
	// Muse command IDs are UUIDv7. Retain the random suffix and variant.
	uid, err := runtimeUUID()
	if err != nil {
		return nil, err
	}
	millis := time.Now().UnixMilli()
	commandID := fmt.Sprintf("%08x-%04x-7%s", millis>>16, millis&0xffff, uid[15:])
	var reply struct {
		Session    struct{ SessionID string }
		ViewCursor *string
	}
	if err := client.call("session/fork", map[string]any{"commandId": commandID, "sessionId": id, "cutPoint": map[string]string{"lastTurnId": order[count-1]}, "excludeItems": true}, &reply); err != nil {
		return nil, err
	}
	if reply.Session.SessionID == "" || reply.Session.SessionID == id {
		return nil, errors.New("Muse returned no independent fork")
	}
	cursor := map[string]string{"provider": "muse", "sessionId": reply.Session.SessionID}
	if reply.ViewCursor != nil {
		cursor["viewCursor"] = *reply.ViewCursor
	}
	return cursor, nil
}
