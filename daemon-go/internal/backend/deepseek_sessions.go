package backend

import (
	"context"
	"encoding/json"
	"errors"
	"math"
	"path/filepath"
	"sort"
	"strings"
)

func deepSeekSeconds(at uint64) uint64 {
	if at > 100_000_000_000 {
		return at / 1000
	}
	return at
}

func (b *FixtureProviderProbeBackend) listDeepSeekSessions(ctx context.Context, binary string, limit int) ([]nativeSessionSummary, error) {
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	var result struct {
		Items []struct {
			Blank                  bool
			ParentSessionID        json.RawMessage
			SessionID, CWD, Origin string
			UpdatedAt              uint64
			Projections            struct{ Values struct{ Title string } }
		}
	}
	err = withDeepSeekHost(ctx, binary, env, func(rpc deepSeekRPC) error {
		raw, ok := rpc("session.list", map[string]any{})
		if !ok || json.Unmarshal(raw, &result) != nil {
			return errors.New("DeepSeek session listing failed")
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	var items []nativeSessionSummary
	for _, row := range result.Items {
		id := strings.TrimSpace(row.SessionID)
		if id == "" || !filepath.IsAbs(row.CWD) || row.Blank || row.Origin == "subagent" || (row.ParentSessionID != nil && string(row.ParentSessionID) != "null") {
			continue
		}
		title := strings.TrimSpace(row.Projections.Values.Title)
		if title == "" {
			title = filepath.Base(row.CWD)
			if title == string(filepath.Separator) || title == ".." {
				chars := []rune(id)
				title = "DeepSeek session " + string(chars[:min(8, len(chars))])
			}
		}
		at := deepSeekSeconds(row.UpdatedAt)
		items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": "deepSeek", "sessionId": id}, CWD: row.CWD, Title: title, Created: at, Updated: at})
		if len(items) == limit {
			break
		}
	}
	return items, nil
}

type deepSeekEvent struct {
	Seq  *uint64
	Type string
	Time uint64
	Data struct {
		Source, Reason struct{ Kind string }
		Content        json.RawMessage
		Message        struct{ Content json.RawMessage }
	}
}

func deepSeekText(raw json.RawMessage) string {
	var parts []struct {
		Type string
		Text *string
	}
	if json.Unmarshal(raw, &parts) != nil {
		return ""
	}
	var texts []string
	for _, part := range parts {
		if part.Type == "text" && part.Text != nil {
			texts = append(texts, *part.Text)
		}
	}
	text := strings.Join(texts, "\n\n")
	if strings.TrimSpace(text) == "" {
		return ""
	}
	return text
}

func (b *FixtureProviderProbeBackend) loadDeepSeekSession(ctx context.Context, binary, id string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return h, err
	}
	var events []deepSeekEvent
	err = withDeepSeekHost(ctx, binary, env, func(rpc deepSeekRPC) error {
		payload := map[string]any{"sessionId": id, "maxMessages": 200}
		seen := map[uint64]bool{}
		for {
			var page struct {
				HasMore bool
				Events  []struct {
					deepSeekEvent
					Event *deepSeekEvent
				}
			}
			raw, ok := rpc("session.history", payload)
			if !ok || json.Unmarshal(raw, &page) != nil {
				return errors.New("DeepSeek history request failed")
			}
			oldest := uint64(math.MaxUint64)
			for _, entry := range page.Events {
				e := entry.deepSeekEvent
				if entry.Event != nil {
					e = *entry.Event
					if e.Seq == nil {
						e.Seq = entry.Seq
					}
				}
				if e.Seq != nil {
					oldest = min(oldest, *e.Seq)
				}
				events = append(events, e)
			}
			if !page.HasMore || oldest == math.MaxUint64 || oldest == 0 || seen[oldest] {
				return nil
			}
			seen[oldest] = true
			payload["beforeSeq"] = oldest
		}
	})
	if err != nil {
		return h, err
	}
	sort.SliceStable(events, func(i, j int) bool {
		a, b := events[i].Seq, events[j].Seq
		return a != nil && (b == nil || *a < *b)
	})
	// User input and turn/start may arrive in either order.
	var turn *nativeTurn
	hasUser := false
	for _, e := range events {
		at := deepSeekSeconds(e.Time)
		user := e.Type == "user/message" && e.Data.Source.Kind == "user"
		if (e.Type == "turn/start" && !hasUser) || (user && (turn == nil || hasUser)) {
			uid, err := runtimeUUID()
			if err != nil {
				return h, err
			}
			h.Turns = append(h.Turns, nativeTurn{ID: uid, Number: len(h.Turns) + 1, Started: true, Start: at, Status: "interrupted", Interruption: "provider"})
			turn = &h.Turns[len(h.Turns)-1]
		}
		if turn == nil {
			continue
		}
		var role, text string
		switch {
		case e.Type == "turn/start":
			turn.Start = min(turn.Start, at)
		case user:
			hasUser = true
			role = "user"
			text = deepSeekText(e.Data.Content)
		case e.Type == "assistant/message":
			role = "assistant"
			text = deepSeekText(e.Data.Message.Content)
		case e.Type == "turn/end":
			switch e.Data.Reason.Kind {
			case "completed", "max-tokens":
				turn.Status = "completed"
			case "aborted", "cancelled", "interrupted":
				turn.Status = "interrupted"
			default:
				turn.Status = "failed"
			}
			end := max(turn.Start, at)
			turn.End = &end
			hasUser = false
		}
		if text == "" {
			continue
		}
		if role == "assistant" && len(h.Messages) > 0 {
			last := &h.Messages[len(h.Messages)-1]
			if last.Role == role && *last.TurnID == turn.ID {
				last.Content += "\n\n" + text
				last.Created = max(last.Created, at)
				continue
			}
		}
		uid, err := runtimeUUID()
		if err != nil {
			return h, err
		}
		h.Messages = append(h.Messages, nativeMessage{ID: uid, TurnID: &turn.ID, Content: text, Role: role, Created: at})
	}
	h.retainRecent()
	return h, nil
}
