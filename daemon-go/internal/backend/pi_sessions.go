package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
)

type piEntry struct {
	Type, ID, ParentID, Role, Text, StopReason string
	Timestamp                                  uint64
}

type piFile struct {
	id, cwd, title   string
	created, updated uint64
	chain            []*piEntry
}

func piTimestamp(raw json.RawMessage) uint64 {
	var n uint64
	if json.Unmarshal(raw, &n) == nil {
		if n > 100000000000 {
			return n / 1000
		}
		return n
	}
	var text string
	if json.Unmarshal(raw, &text) == nil {
		if stamp, err := time.Parse(time.RFC3339, text); err == nil && stamp.Unix() > 0 {
			return uint64(stamp.Unix())
		}
	}
	return 0
}

func piText(raw json.RawMessage) string {
	var text string
	if json.Unmarshal(raw, &text) != nil {
		var parts []struct {
			Type string
			Text *string
		}
		if json.Unmarshal(raw, &parts) != nil {
			return ""
		}
		var blocks []string
		for _, part := range parts {
			if part.Type == "text" && part.Text != nil {
				blocks = append(blocks, *part.Text)
			}
		}
		text = strings.Join(blocks, "\n\n")
	}
	if strings.TrimSpace(text) == "" {
		return ""
	}
	return text
}

func parsePiFile(ctx context.Context, provider, path string) (piFile, error) {
	var s piFile
	info, err := os.Stat(path)
	if err != nil || !info.Mode().IsRegular() {
		return s, errors.New("native session file is unavailable")
	}
	file, err := os.Open(path)
	if err != nil {
		return s, err
	}
	defer file.Close()
	s.updated = uint64(max(0, info.ModTime().Unix()))
	entries := map[string]*piEntry{}
	var last *piEntry
	scanner := bufio.NewScanner(file)
	scanner.Buffer(nil, 48<<20)
	for scanner.Scan() {
		if ctx.Err() != nil {
			return s, ctx.Err()
		}
		var row struct {
			Type, ID, ParentID, CWD, Title, Name string
			Timestamp, UpdatedAt                 json.RawMessage
			Message                              struct {
				Role, StopReason   string
				Content, Timestamp json.RawMessage
			}
		}
		if !utf8.Valid(scanner.Bytes()) {
			break
		}
		if json.Unmarshal(scanner.Bytes(), &row) != nil {
			continue
		}
		title := strings.TrimSpace(row.Title)
		switch row.Type {
		case "session":
			s.id, s.cwd, s.created = row.ID, row.CWD, piTimestamp(row.Timestamp)
			s.updated = max(s.updated, s.created)
			if s.title == "" {
				s.title = title
			}
			continue
		case "title":
			if title != "" {
				s.title = title
			}
			s.updated = max(s.updated, piTimestamp(row.UpdatedAt))
			continue
		case "session_info":
			if name := strings.TrimSpace(row.Name); name != "" {
				s.title = name
			}
		case "title_change":
			if title != "" {
				s.title = title
			}
		}
		if row.ID == "" {
			continue
		}
		stamp := max(piTimestamp(row.Timestamp), piTimestamp(row.Message.Timestamp))
		s.updated = max(s.updated, stamp)
		last = &piEntry{row.Type, row.ID, row.ParentID, row.Message.Role, piText(row.Message.Content), row.Message.StopReason, stamp}
		entries[row.ID] = last
	}
	if err := scanner.Err(); err != nil {
		return s, err
	}
	if s.id == "" || !filepath.IsAbs(s.cwd) {
		return s, errors.New("missing native session ID or absolute directory")
	}
	if s.created == 0 {
		s.created = s.updated
	}
	// A JSONL file may contain abandoned branches. Follow only the last
	// entry's ancestors and consume each ID once to bound corrupt cycles.
	for last != nil {
		if provider == "ohMyPi" && last.Type == "reset_boundary" {
			break
		}
		s.chain = append(s.chain, last)
		delete(entries, last.ID)
		last = entries[last.ParentID]
	}
	slices.Reverse(s.chain)
	if s.title == "" {
		for _, e := range s.chain {
			if e.Type == "message" && e.Role == "user" {
				words := strings.Fields(e.Text)
				s.title = strings.Join(words[:min(8, len(words))], " ")
				if chars := []rune(s.title); len(chars) > 58 {
					s.title = string(chars[:57]) + "…"
				}
				break
			}
		}
	}
	return s, nil
}

func piSessionRoots(provider string) ([]string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return nil, err
	}
	expand := func(path string) string {
		if path == "~" {
			return home
		}
		if suffix, ok := strings.CutPrefix(path, "~/"); ok {
			return filepath.Join(home, suffix)
		}
		return path
	}
	agent := expand(os.Getenv("PI_CODING_AGENT_DIR"))
	if provider == "ohMyPi" {
		if agent == "" {
			agent = filepath.Join(home, ".omp", "agent")
		}
		roots := []string{filepath.Join(agent, "sessions")}
		profiles := filepath.Join(home, ".omp", "profiles")
		children, _ := os.ReadDir(profiles)
		for _, child := range children {
			roots = append(roots, filepath.Join(profiles, child.Name(), "agent", "sessions"))
		}
		return roots, nil
	}
	if path := os.Getenv("PI_CODING_AGENT_SESSION_DIR"); path != "" {
		return []string{expand(path)}, nil
	}
	if agent == "" {
		agent = filepath.Join(home, ".pi", "agent")
	}
	roots := []string{}
	var settings struct{ SessionDir string }
	if data, err := os.ReadFile(filepath.Join(agent, "settings.json")); err == nil && json.Unmarshal(data, &settings) == nil {
		if path := expand(settings.SessionDir); filepath.IsAbs(path) {
			roots = append(roots, path)
		}
	}
	return append(roots, filepath.Join(agent, "sessions")), nil
}

func listPiFiles(ctx context.Context, provider string) ([]nativeSessionSummary, error) {
	roots, err := piSessionRoots(provider)
	if err != nil {
		return nil, err
	}
	var items []nativeSessionSummary
	seen := map[string]bool{}
	add := func(path string) {
		if filepath.Ext(path) != ".jsonl" || !utf8.ValidString(path) {
			return
		}
		s, err := parsePiFile(ctx, provider, path)
		if err != nil || seen[s.id] {
			return
		}
		seen[s.id] = true
		if s.title != "" {
			cursor := map[string]string{"provider": provider, "sessionId": s.id, "sessionFile": path}
			items = append(items, nativeSessionSummary{Cursor: cursor, Title: s.title, CWD: s.cwd, Created: s.created, Updated: s.updated})
		}
	}
	// Follow linked provider roots and project folders, but no deeper.
	for _, root := range roots {
		files, _ := os.ReadDir(root)
		for _, file := range files {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			path := filepath.Join(root, file.Name())
			if filepath.Ext(path) == ".jsonl" {
				add(path)
				continue
			}
			if !file.IsDir() && file.Type()&os.ModeSymlink == 0 {
				continue
			}
			children, _ := os.ReadDir(path)
			for _, child := range children {
				if ctx.Err() != nil {
					return nil, ctx.Err()
				}
				add(filepath.Join(path, child.Name()))
			}
		}
	}
	return items, ctx.Err()
}

func (s piFile) history() (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	users := 0
	for _, e := range s.chain {
		if e.Type == "message" && e.Role == "user" {
			users++
		}
	}
	for _, e := range s.chain {
		if e.Type != "message" {
			continue
		}
		switch e.Role {
		case "user":
			id, err := runtimeUUID()
			if err != nil {
				return h, err
			}
			h.Turns = append(h.Turns, nativeTurn{ID: id, Number: len(h.Turns) + 1, Status: "interrupted", Started: true, Interruption: "provider", Start: e.Timestamp})
		case "assistant":
			if len(h.Turns) == 0 {
				continue
			}
			turn := &h.Turns[len(h.Turns)-1]
			switch e.StopReason {
			case "error":
				turn.Status = "failed"
			case "aborted", "cancelled", "length":
				turn.Status = "interrupted"
			default:
				turn.Status = "completed"
			}
			end := max(turn.Start, e.Timestamp)
			turn.End = &end
		default:
			continue
		}
		if e.Text == "" || len(h.Turns) <= users-100 {
			continue
		}
		turn := h.Turns[len(h.Turns)-1]
		if e.Role == "assistant" && len(h.Messages) > 0 {
			prev := &h.Messages[len(h.Messages)-1]
			if prev.Role == e.Role && prev.TurnID != nil && *prev.TurnID == turn.ID {
				prev.Content += "\n\n" + e.Text
				prev.Created = max(prev.Created, e.Timestamp)
				continue
			}
		}
		id, err := runtimeUUID()
		if err != nil {
			return h, err
		}
		h.Messages = append(h.Messages, nativeMessage{ID: id, TurnID: &turn.ID, Role: e.Role, Content: e.Text, Created: e.Timestamp})
	}
	return h, nil
}
