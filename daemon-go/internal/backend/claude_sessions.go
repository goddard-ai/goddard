package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func claudeConfig() (string, error) {
	if path := os.Getenv("CLAUDE_CONFIG_DIR"); path != "" {
		return path, nil
	}
	home, err := os.UserHomeDir()
	return filepath.Join(home, ".claude"), err
}

type claudeEntry struct {
	Type, Timestamp, CWD, CustomTitle, AITitle string
	UUID, ParentUUID                           *string
	IsSidechain, IsMeta                        bool
	Message                                    struct{ Content json.RawMessage }
}

func (e claudeEntry) content() (string, bool) {
	prompt := e.Type == "user" && !e.IsMeta
	raw := e.Message.Content
	if len(raw) == 0 {
		return "", false
	}
	if raw[0] == '"' {
		var s string
		if json.Unmarshal(raw, &s) != nil {
			return "", false
		}
		return s, prompt
	}
	var blocks []struct {
		Type string
		Text *string
	}
	if json.Unmarshal(raw, &blocks) != nil {
		return "", false
	}
	var parts []string
	for _, block := range blocks {
		if block.Type == "tool_result" {
			prompt = false
		}
		if block.Type == "text" && block.Text != nil {
			parts = append(parts, *block.Text)
		}
	}
	return strings.Join(parts, "\n\n"), prompt && len(blocks) > 0
}

func scanClaude(ctx context.Context, reader io.Reader, visit func([]byte)) error {
	scanner := bufio.NewScanner(reader)
	scanner.Buffer(nil, 48<<20)
	for scanner.Scan() {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		visit(scanner.Bytes())
	}
	return scanner.Err()
}

func claudeTitle(prompt string) string {
	words := strings.Fields(prompt)
	title := strings.Join(words[:min(7, len(words))], " ")
	if runes := []rune(title); len(runes) > 54 {
		return string(runes[:53]) + "…"
	}
	return title
}

func claudeCursor(id string) map[string]string {
	return map[string]string{"provider": "claude", "sessionId": id}
}

func claudeIndex(ctx context.Context, path string) (map[string]nativeSessionSummary, error) {
	file, err := os.Open(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	defer file.Close()
	index := make(map[string]nativeSessionSummary)
	err = scanClaude(ctx, file, func(line []byte) {
		var row struct {
			SessionID, Display, Project string
			Timestamp                   uint64
		}
		if json.Unmarshal(line, &row) != nil || !filepath.IsAbs(row.Project) || strings.TrimSpace(row.Display) == "" {
			return
		}
		if _, err := wireuuid.Normalize(row.SessionID); err != nil {
			return
		}
		s, ok := index[row.SessionID]
		if !ok {
			s.Cursor = claudeCursor(row.SessionID)
			s.Title = claudeTitle(row.Display)
		}
		s.CWD = row.Project
		at := row.Timestamp
		if at > 10_000_000_000 {
			at /= 1000
		}
		if s.Created == 0 || (at > 0 && at < s.Created) {
			s.Created = at
		}
		s.Updated = max(s.Updated, at)
		index[row.SessionID] = s
	})
	return index, err
}

type claudeFile struct {
	id, path string
	size     int64
	modified uint64
}

func (f claudeFile) summary(ctx context.Context) (nativeSessionSummary, bool) {
	s := nativeSessionSummary{Cursor: claudeCursor(f.id), Updated: f.modified}
	file, err := os.Open(f.path)
	if err != nil {
		return s, false
	}
	defer file.Close()
	// Match the CLI picker cost even for very large JSONL transcripts.
	const edge = 256 << 10
	var input io.Reader = file
	if f.size > 2*edge {
		input = io.MultiReader(io.LimitReader(file, edge), strings.NewReader("\n"), io.NewSectionReader(file, f.size-edge, edge))
	}
	var custom, ai, prompt string
	var seenPrompt, seenTime bool
	err = scanClaude(ctx, input, func(line []byte) {
		var e claudeEntry
		if json.Unmarshal(line, &e) != nil {
			return
		}
		if s.CWD == "" {
			s.CWD = e.CWD
		}
		if stamp, err := time.Parse(time.RFC3339, e.Timestamp); err == nil && stamp.Unix() >= 0 {
			at := uint64(stamp.Unix())
			if !seenTime || at < s.Created {
				s.Created = at
				seenTime = true
			}
			s.Updated = max(s.Updated, at)
		}
		switch e.Type {
		case "custom-title":
			if value := strings.TrimSpace(e.CustomTitle); value != "" {
				custom = value
			}
		case "ai-title":
			if value := strings.TrimSpace(e.AITitle); value != "" {
				ai = value
			}
		case "user":
			if !seenPrompt {
				if value, ok := e.content(); ok {
					seenPrompt = true
					prompt = claudeTitle(value)
				}
			}
		}
	})
	if err != nil || !filepath.IsAbs(s.CWD) {
		return s, false
	}
	if info, err := os.Stat(s.CWD); err != nil || !info.IsDir() {
		return s, false
	}
	if !seenTime {
		s.Created = f.modified
	}
	s.Title = custom
	if s.Title == "" {
		s.Title = ai
	}
	if s.Title == "" {
		s.Title = prompt
	}
	return s, s.Title != ""
}

func listClaudeSessions(ctx context.Context, limit int) ([]nativeSessionSummary, error) {
	root, err := claudeConfig()
	if err != nil {
		return nil, err
	}
	projects := filepath.Join(root, "projects")
	dirs, err := os.ReadDir(projects)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	// An empty index is authoritative. Only fall back to scanning all
	// transcripts when the interactive CLI index is absent.
	index, err := claudeIndex(ctx, filepath.Join(root, "history.jsonl"))
	if err != nil {
		return nil, err
	}
	var files []claudeFile
	for _, dir := range dirs {
		if !dir.IsDir() {
			continue
		}
		project := filepath.Join(projects, dir.Name())
		entries, _ := os.ReadDir(project)
		for _, entry := range entries {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			id, ok := strings.CutSuffix(entry.Name(), ".jsonl")
			if !ok {
				continue
			}
			if _, ok := index[id]; index != nil && !ok {
				continue
			}
			if _, err := wireuuid.Normalize(id); err != nil {
				continue
			}
			info, err := entry.Info()
			if err != nil || !info.Mode().IsRegular() || info.Size() == 0 {
				continue
			}
			files = append(files, claudeFile{id, filepath.Join(project, entry.Name()), info.Size(), uint64(max(0, info.ModTime().Unix()))})
		}
	}
	sort.SliceStable(files, func(i, j int) bool { return files[i].modified > files[j].modified })
	var catalog []nativeSessionSummary
	for _, file := range files {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		s, ok := file.summary(ctx)
		if index != nil {
			row := index[file.id]
			if !ok {
				s = row
			}
			s.CWD = row.CWD
			if row.Created > 0 {
				s.Created = min(s.Created, row.Created)
			}
			s.Updated = max(s.Updated, row.Updated, file.modified)
		} else if !ok {
			continue
		}
		catalog = append(catalog, s)
		if index == nil && len(catalog) == limit {
			break
		}
	}
	return catalog, ctx.Err()
}

func loadClaudeSession(ctx context.Context, id string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	if _, err := wireuuid.Normalize(id); err != nil {
		return h, errors.New("invalid Claude session ID")
	}
	root, err := claudeConfig()
	if err != nil {
		return h, err
	}
	projects := filepath.Join(root, "projects")
	dirs, err := os.ReadDir(projects)
	if err != nil {
		return h, err
	}
	var file *os.File
	for _, dir := range dirs {
		path := filepath.Join(projects, dir.Name(), id+".jsonl")
		if info, err := os.Stat(path); err == nil && info.Mode().IsRegular() && info.Size() > 0 {
			file, err = os.Open(path)
			if err != nil {
				return h, err
			}
			break
		}
	}
	if file == nil {
		return h, errors.New("Claude session not found")
	}
	defer file.Close()
	// Keep only the fields needed to walk the active branch. In particular,
	// image payloads, tool responses and private thinking can be large.
	type node struct {
		parent     *string
		role, text string
		prompt     bool
		at         uint64
	}
	nodes := map[string]node{}
	var leaf *string
	err = scanClaude(ctx, file, func(line []byte) {
		var e claudeEntry
		if json.Unmarshal(line, &e) != nil || e.UUID == nil || e.IsSidechain {
			return
		}
		stamp, err := time.Parse(time.RFC3339, e.Timestamp)
		if err != nil || stamp.Unix() < 0 {
			stamp = time.Now()
		}
		n := node{parent: e.ParentUUID, role: e.Type, at: uint64(stamp.Unix())}
		switch e.Type {
		case "user", "assistant":
			n.text, n.prompt = e.content()
			if e.Type == "user" && !n.prompt {
				n.text = ""
			}
		case "system", "progress", "attachment":
		default:
			return
		}
		nodes[*e.UUID] = n
		leaf = e.UUID
	})
	if err != nil {
		return h, err
	}
	var branch []string
	seen := map[string]bool{}
	turns := 0
	for leaf != nil {
		key := *leaf
		n, ok := nodes[key]
		if !ok {
			break
		}
		if seen[key] {
			return h, errors.New("cycle in Claude session")
		}
		seen[key] = true
		branch = append(branch, key)
		if n.prompt {
			turns++
		}
		leaf = n.parent
	}
	slices.Reverse(branch)
	for _, key := range branch {
		n := nodes[key]
		if n.role != "user" && n.role != "assistant" {
			continue
		}
		if n.prompt {
			uid, err := runtimeUUID()
			if err != nil {
				return h, err
			}
			h.Turns = append(h.Turns, nativeTurn{ID: uid, Number: len(h.Turns) + 1, Status: "completed", Started: true, Start: n.at, End: &n.at})
		}
		if len(h.Turns) == 0 {
			continue
		}
		t := &h.Turns[len(h.Turns)-1]
		t.ResumeAt = key
		end := max(*t.End, n.at)
		t.End = &end
		if len(h.Turns) <= turns-100 || strings.TrimSpace(n.text) == "" {
			continue
		}
		if n.role == "assistant" && len(h.Messages) > 0 {
			prev := &h.Messages[len(h.Messages)-1]
			if prev.TurnID == t.ID && prev.Role == "assistant" {
				prev.Content += "\n\n" + n.text
				prev.Created = max(prev.Created, n.at)
				continue
			}
		}
		uid, err := runtimeUUID()
		if err != nil {
			return h, err
		}
		h.Messages = append(h.Messages, nativeMessage{ID: uid, TurnID: t.ID, Role: n.role, Content: n.text, Created: n.at})
	}
	return h, nil
}
