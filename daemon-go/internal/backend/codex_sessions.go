package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *FixtureProviderProbeBackend) codexRequest(ctx context.Context, binary, method string, params map[string]any, result any) error {
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return err
	}
	return withCodexServer(ctx, binary, resumeDirectory(""), env, func(call codexCall) error {
		return call(method, params, result)
	})
}

func (b *FixtureProviderProbeBackend) listCodexSessions(ctx context.Context, binary string, limit int) ([]nativeSessionSummary, error) {
	var result struct {
		Data []struct {
			ID, CWD, Name, Preview string
			CreatedAt              uint64
			UpdatedAt, RecencyAt   *uint64
			Ephemeral              bool
			ParentThreadID         json.RawMessage
		}
	}
	err := b.codexRequest(ctx, binary, "thread/list", map[string]any{
		"limit": limit, "sortKey": "updated_at", "sortDirection": "desc", "sourceKinds": []string{"cli"},
	}, &result)
	if err != nil {
		return nil, err
	}
	var items []nativeSessionSummary
	for _, row := range result.Data {
		id := strings.TrimSpace(row.ID)
		if id == "" || row.Ephemeral || (row.ParentThreadID != nil && string(row.ParentThreadID) != "null") || !filepath.IsAbs(row.CWD) {
			continue
		}
		if info, err := os.Stat(row.CWD); err != nil || !info.IsDir() {
			continue
		}
		title := strings.TrimSpace(row.Name)
		if title == "" {
			title = nativePromptTitle(row.Preview)
		}
		if title == "" {
			continue
		}
		updated := row.CreatedAt
		if row.RecencyAt != nil {
			updated = *row.RecencyAt
		} else if row.UpdatedAt != nil {
			updated = *row.UpdatedAt
		}
		items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": "codex", "threadId": id}, Title: title, CWD: row.CWD, Created: row.CreatedAt, Updated: max(updated, row.CreatedAt)})
		if len(items) == limit {
			break
		}
	}
	return items, nil
}

type codexNativeTurn struct {
	ID, Status  string
	StartedAt   uint64
	CompletedAt *uint64
	Items       []struct {
		Type, Text string
		Content    json.RawMessage
	}
}

func (b *FixtureProviderProbeBackend) loadCodexSession(ctx context.Context, binary, thread string, visible int) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	if strings.TrimSpace(thread) == "" {
		return h, nil
	}
	var result struct {
		Thread struct{ Turns []codexNativeTurn }
	}
	if err := b.codexRequest(ctx, binary, "thread/read", map[string]any{"threadId": thread, "includeTurns": true}, &result); err != nil {
		return h, err
	}
	for i, row := range result.Thread.Turns {
		id, err := wireuuid.Normalize(row.ID)
		if err != nil {
			id, err = runtimeUUID()
			if err != nil {
				return h, err
			}
		}
		t := nativeTurn{ID: id, Number: i + 1, Status: "completed", Started: true, Start: row.StartedAt, End: row.CompletedAt}
		if t.End == nil {
			t.End = &row.StartedAt
		}
		switch row.Status {
		case "failed":
			t.Status = "failed"
		case "inProgress", "interrupted":
			t.Status = "interrupted"
			t.Interruption = "provider"
			if row.Status == "inProgress" {
				t.End = nil
			}
		}
		h.Turns = append(h.Turns, t)
		if visible > 0 && i < len(result.Thread.Turns)-visible {
			continue
		}
		for _, item := range row.Items {
			msg := nativeMessage{TurnID: &id, Created: row.StartedAt}
			switch item.Type {
			case "userMessage":
				msg.Role = "user"
				var parts []struct {
					Type string
					Text *string
				}
				if json.Unmarshal(item.Content, &parts) != nil {
					continue
				}
				var texts []string
				for _, p := range parts {
					if p.Type == "text" && p.Text != nil {
						texts = append(texts, *p.Text)
					}
				}
				msg.Content = strings.Join(texts, "\n\n")
			case "agentMessage":
				msg.Role = "assistant"
				msg.Content = item.Text
				if t.End != nil {
					msg.Created = *t.End
				}
			default:
				continue
			}
			if strings.TrimSpace(msg.Content) == "" {
				continue
			}
			msg.ID, err = runtimeUUID()
			if err != nil {
				return h, err
			}
			h.Messages = append(h.Messages, msg)
		}
	}
	return h, nil
}
