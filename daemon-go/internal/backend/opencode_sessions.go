package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net/url"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

func listOpenCodeSessions(ctx context.Context, limit int) ([]nativeSessionSummary, error) {
	reader := attachOpenCode(ctx)
	if reader == nil {
		return nil, ctx.Err()
	}
	defer reader.close()
	var items []nativeSessionSummary
	query := url.Values{"limit": {strconv.Itoa(min(100, limit))}, "parentID": {"null"}, "order": {"desc"}}
	for range 20 {
		var page struct {
			Data []struct {
				ID, Title string
				Location  struct{ Directory string }
				Time      struct{ Created, Updated float64 }
			}
			Cursor struct{ Next *string }
		}
		raw, ok := reader.get("/api/session?"+query.Encode(), openCodeCatalogLimit)
		if !ok || json.Unmarshal(raw, &page) != nil || page.Data == nil {
			return nil, errors.New("OpenCode could not list sessions")
		}
		for _, row := range page.Data {
			id := strings.TrimSpace(row.ID)
			cwd := strings.TrimSpace(row.Location.Directory)
			if id == "" || !filepath.IsAbs(cwd) {
				continue
			}
			title := strings.TrimSpace(row.Title)
			if title == "" {
				chars := []rune(id)
				title = "OpenCode session " + string(chars[:min(8, len(chars))])
			}
			created := uint64(max(0, row.Time.Created) / 1000)
			updated := uint64(max(0, row.Time.Updated) / 1000)
			items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": "openCode", "sessionId": id, "directory": row.Location.Directory}, Title: title, CWD: cwd, Created: created, Updated: max(created, updated)})
			if len(items) == limit {
				return items, nil
			}
		}
		if len(page.Data) == 0 || page.Cursor.Next == nil {
			break
		}
		query.Del("order")
		query.Set("cursor", *page.Cursor.Next)
	}
	return items, nil
}

// Decode only fields used for display and turn boundaries. Provider
// state, tool arguments and reasoning must stay out of imported messages.
type openCodeMessage struct {
	Type, Text, Finish string
	Error              json.RawMessage
	Time               struct {
		Created             float64
		Completed, Streamed *float64
	}
	Content []struct{ Type, Text string }
}

func loadOpenCodeSession(ctx context.Context, id string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	if strings.TrimSpace(id) == "" {
		return h, nil
	}
	reader := attachOpenCode(ctx)
	if reader == nil {
		return h, errors.New("the OpenCode background service is not running")
	}
	defer reader.close()
	raw, ok := reader.get("/api/experimental/session/"+url.PathEscape(id)+"/export?sanitize=false", 64<<20)
	var export struct {
		Data struct{ Messages []openCodeMessage }
	}
	if !ok || json.Unmarshal(raw, &export) != nil || export.Data.Messages == nil {
		return h, errors.New("OpenCode could not export session")
	}
	// Older exports lack idle markers. Until one is observed, distinguish
	// follow-up prompts from steers by the preceding step's completion.
	var open, marked, migrated bool
	var completed *float64
	var events []nativeEvent
	turns := 0
	for _, m := range export.Data.Messages {
		switch m.Type {
		case "idle":
			open = false
			marked = true
		case "user":
			prompt := !open || (migrated && (completed == nil || m.Time.Created >= *completed))
			open = true
			if prompt {
				turns++
			}
			events = append(events, nativeEvent{role: "user", prompt: prompt, text: strings.TrimSpace(m.Text)})
		case "assistant":
			handedBack := (m.Error == nil || string(m.Error) == "null") && (m.Finish == "tool-calls" || m.Finish == "unknown")
			migrated = !marked && m.Time.Streamed == nil && !handedBack
			completed = m.Time.Completed
			for _, part := range m.Content {
				if part.Type == "text" && strings.TrimSpace(part.Text) != "" {
					events = append(events, nativeEvent{role: "assistant", text: strings.TrimSpace(part.Text), separateMessage: len(events) > 0 && events[len(events)-1].role == "user"})
				}
			}
		}
	}
	for _, event := range events {
		if err := h.applyCompleted(event, turns); err != nil {
			return h, err
		}
	}
	now := uint64(time.Now().Unix())
	for i := range h.Messages {
		h.Messages[i].Created = now
	}
	return h, nil
}
