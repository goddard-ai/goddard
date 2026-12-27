package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"
)

func copilotRoot() string {
	home := os.Getenv("COPILOT_HOME")
	if home == "" {
		dir, err := os.UserHomeDir()
		if err != nil {
			return ""
		}
		home = filepath.Join(dir, ".copilot")
	}
	return filepath.Join(home, "session-state")
}

type copilotEvent struct {
	ID              *string
	Type, Timestamp string
	AgentID         json.RawMessage
	Data            struct {
		Content, Title *string
		Context        struct{ CWD *string }
	}
}

func readCopilot(ctx context.Context, root, id string, visit func(copilotEvent)) error {
	if root == "" || id == "" || id == ".." || strings.ContainsAny(id, "/\\\x00") {
		return os.ErrInvalid
	}
	file, err := os.Open(filepath.Join(root, id, "events.jsonl"))
	if err != nil {
		return err
	}
	defer file.Close()
	return scanNativeLines(ctx, file, func(line []byte) {
		var e copilotEvent
		if json.Unmarshal(line, &e) == nil {
			visit(e)
		}
	})
}

func listCopilotSessions(ctx context.Context) ([]nativeSessionSummary, error) {
	root := copilotRoot()
	if info, err := os.Stat(root); err != nil || !info.IsDir() {
		return nil, nil
	}
	dirs, err := os.ReadDir(root)
	if err != nil {
		return nil, err
	}
	home, _ := os.UserHomeDir()
	var items []nativeSessionSummary
	for _, dir := range dirs {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if !dir.IsDir() {
			continue
		}
		id := dir.Name()
		s := nativeSessionSummary{Cursor: map[string]string{"provider": "copilot", "sessionId": id}, CWD: home}
		var seen, started, prompted bool
		var title *string
		err := readCopilot(ctx, root, id, func(e copilotEvent) {
			stamp, err := time.Parse(time.RFC3339, e.Timestamp)
			start := !started && e.Type == "session.start"
			if err == nil && stamp.Unix() >= 0 {
				s.Updated = uint64(stamp.Unix())
				if !seen || start {
					s.Created = s.Updated
				}
			}
			seen = true
			if start {
				started = true
				if e.Data.Context.CWD != nil {
					s.CWD = *e.Data.Context.CWD
				}
			}
			if e.Type == "session.title_changed" {
				title = e.Data.Title
			}
			if e.Type == "user.message" && !prompted {
				prompted = true
				if e.Data.Content != nil {
					first, _, _ := strings.Cut(*e.Data.Content, "\n")
					runes := []rune(strings.TrimSpace(first))
					s.Title = string(runes[:min(80, len(runes))])
				}
			}
		})
		if err != nil {
			continue
		}
		if title != nil {
			s.Title = strings.TrimSpace(*title)
		}
		if s.Title == "" {
			runes := []rune(id)
			s.Title = "Copilot session " + string(runes[:min(8, len(runes))])
		}
		items = append(items, s)
	}
	return items, ctx.Err()
}

func loadCopilotSession(ctx context.Context, id string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	var messages []nativeEvent
	turns := 0
	err := readCopilot(ctx, copilotRoot(), id, func(e copilotEvent) {
		if e.AgentID != nil || (e.Type != "user.message" && e.Type != "assistant.message") {
			return
		}
		stamp, err := time.Parse(time.RFC3339, e.Timestamp)
		if err != nil || stamp.Unix() < 0 {
			stamp = time.Now()
		}
		event := nativeEvent{role: "assistant", resume: e.ID, at: uint64(stamp.Unix())}
		if e.Data.Content != nil {
			event.text = *e.Data.Content
		}
		if e.Type == "user.message" {
			turns++
			event.role = "user"
			event.prompt = true
			event.text = strings.TrimSpace(event.text)
		}
		messages = append(messages, event)
	})
	if err != nil {
		// Copilot treats missing or invalid native IDs as an empty transcript.
		if ctx.Err() != nil {
			return h, ctx.Err()
		}
		var pathErr *os.PathError
		if !errors.As(err, &pathErr) && !errors.Is(err, os.ErrInvalid) {
			return h, err
		}
		return h, nil
	}
	for _, e := range messages {
		if err := h.applyCompleted(e, turns); err != nil {
			return h, err
		}
	}
	return h, nil
}

func (b *FixtureProviderProbeBackend) forkCopilotSession(ctx context.Context, req providerForkRequest) (map[string]string, error) {
	var ids []string
	if err := readCopilot(ctx, copilotRoot(), *req.SessionID, func(e copilotEvent) {
		if e.AgentID == nil && e.Type == "user.message" && e.ID != nil {
			ids = append(ids, *e.ID)
		}
	}); err != nil {
		return nil, err
	}
	count := *req.TurnCount
	if count > uint64(len(ids)) {
		return nil, errors.New("Copilot fork exceeds native turn count")
	}
	params := map[string]any{"sessionId": *req.SessionID, "name": *req.Title}
	// The boundary is exclusive. Omitting it retains the entire session.
	if count < uint64(len(ids)) {
		params["toEventId"] = ids[count]
	}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	raw := copilotRequest(ctx, *req.Binary, *req.CWD, env, "sessions.fork", params)
	var result struct{ SessionID string }
	if json.Unmarshal(raw, &result) != nil || result.SessionID == "" || result.SessionID == *req.SessionID {
		return nil, errors.New("Copilot returned no independent session")
	}
	return map[string]string{"provider": "copilot", "sessionId": result.SessionID}, nil
}
