package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

type nativeSessionSummary struct {
	Cursor  map[string]string `json:"cursor"`
	Title   string            `json:"title"`
	CWD     string            `json:"cwd"`
	Missing bool              `json:"cwd_missing"`
	Created uint64            `json:"created_at"`
	Updated uint64            `json:"updated_at"`
}

type nativeHistory struct {
	Messages []nativeMessage `json:"messages"`
	Turns    []nativeTurn    `json:"turns"`
}
type nativeMessage struct {
	ID        string  `json:"id"`
	TurnID    *string `json:"turn_id"`
	Role      string  `json:"role"`
	Content   string  `json:"content"`
	Created   uint64  `json:"created_at"`
	Streaming bool    `json:"streaming"`
}
type nativeTurn struct {
	ID           string  `json:"id"`
	Number       int     `json:"turn_count"`
	Status       string  `json:"status"`
	Started      bool    `json:"provider_turn_started"`
	ResumeAt     *string `json:"provider_resume_at,omitempty"`
	Interruption string  `json:"interruption,omitempty"`
	Start        uint64  `json:"started_at"`
	End          *uint64 `json:"completed_at"`
	Checkpoint   any     `json:"checkpoint"`
}

func resumeDirectory(path string) string {
	for path != "" {
		if info, err := os.Stat(path); err == nil && info.IsDir() {
			return path
		}
		parent := filepath.Dir(path)
		if parent == path || parent == "." {
			break
		}
		path = parent
	}
	fallback := filepath.Join(os.TempDir(), fmt.Sprintf("waku-provider-session-catalog-%d", os.Getpid()))
	if os.MkdirAll(fallback, 0700) == nil {
		return fallback
	}
	return os.TempDir()
}

func sessionCatalogReply(status string, items []nativeSessionSummary) (json.RawMessage, error) {
	if items == nil {
		items = []nativeSessionSummary{}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerSessions", "status": status, "sessions": items}})
}

func (b *FixtureProviderProbeBackend) providerSessions(ctx context.Context, kind string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "provider", "limit", "cursor", "cwd", "updatedAt")
	if err != nil {
		return nil, err
	}
	list := kind == "listProviderSessions"
	var provider string
	var limit *uint64
	var cwd *string
	var updated *uint64
	var cursor struct {
		Provider                         string
		SessionID, SessionFile, ThreadID *string
	}
	if list {
		if json.Unmarshal(fields["provider"], &provider) != nil || json.Unmarshal(fields["limit"], &limit) != nil || limit == nil {
			return nil, errors.New("invalid provider catalog request")
		}
	} else {
		if json.Unmarshal(fields["cursor"], &cursor) != nil || json.Unmarshal(fields["cwd"], &cwd) != nil || cwd == nil || (fields["updatedAt"] != nil && json.Unmarshal(fields["updatedAt"], &updated) != nil) {
			return nil, errors.New("invalid provider session request")
		}
		provider = cursor.Provider
	}
	if provider == "openCode2" {
		provider = "openCode"
	}
	if _, _, ok := providers.FallbackCatalog(provider, nil); !ok {
		return nil, errors.New("invalid provider")
	}
	if list && *limit == 0 {
		return sessionCatalogReply("ready", nil)
	}
	settings, err := b.ReadSettings()
	if err != nil {
		return nil, err
	}
	var config struct {
		Disabled  []string          `json:"disabled_providers"`
		Overrides map[string]string `json:"provider_binary_overrides"`
	}
	if err := json.Unmarshal(settings, &config); err != nil {
		return nil, err
	}
	if list && slices.Contains(config.Disabled, provider) {
		return sessionCatalogReply("ready", nil)
	}
	var override *string
	if value, ok := config.Overrides[provider]; ok {
		override = &value
	}
	var binary string
	// Copilot replay reads local events even after its CLI has been removed.
	if list || provider != "copilot" {
		binary, err = b.ResolveProviderBinary(ctx, provider, override)
	}
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if list {
			return sessionCatalogReply("binaryMissing", nil)
		}
		return nil, err
	}
	if provider == "antigravity" && list {
		return sessionCatalogReply("unsupported", nil)
	}
	if !list {
		nativeID := cursor.SessionID
		if provider == "codex" || provider == "amp" {
			nativeID = cursor.ThreadID
		}
		if nativeID == nil {
			return nil, errors.New("missing session ID")
		}
		directory := resumeDirectory(*cwd)
		var history nativeHistory
		switch provider {
		case "deepSeek":
			history, err = b.loadDeepSeekSession(ctx, binary, *nativeID)
		case "openCode":
			history, err = loadOpenCodeSession(ctx, *nativeID)
		case "muse":
			history, err = b.loadMuseSession(ctx, binary, *nativeID)
		case "amp":
			history, err = b.loadAmpSession(ctx, binary, directory, *nativeID)
		case "codex":
			history, err = b.loadCodexSession(ctx, binary, *nativeID, 100)
		case "copilot":
			history, err = loadCopilotSession(ctx, *nativeID)
		case "claude":
			history, err = loadClaudeSession(ctx, *nativeID)
		case "pi", "ohMyPi":
			if cursor.SessionFile == nil {
				return nil, errors.New("native session file required")
			}
			session, err := parsePiFile(ctx, provider, *cursor.SessionFile)
			if err != nil {
				return nil, err
			}
			if session.id != *nativeID {
				return nil, errors.New("native session file belongs to a different session")
			}
			history, err = session.history()
			if err != nil {
				return nil, err
			}
		case "cursor", "devin", "fx", "goose", "grok", "kimi", "droid":
			replay := acpReplay{provider: provider, id: *nativeID, fallback: uint64(time.Now().Unix()), history: nativeHistory{Turns: []nativeTurn{}}}
			if updated != nil && *updated > 0 {
				replay.fallback = *updated
			}
			if strings.TrimSpace(replay.id) != "" {
				if _, _, err := b.acpSessions(ctx, binary, provider, directory, 0, &replay); err != nil {
					return nil, err
				}
			}
			history = replay.finish()
		default:
			return nil, errors.New("native session import is unavailable for this provider")
		}
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerSessionHistory", "history": history, "resolvedCwd": directory}})
	}
	var items []nativeSessionSummary
	switch provider {
	case "deepSeek":
		items, err = b.listDeepSeekSessions(ctx, binary, int(min(*limit, 500)))
	case "openCode":
		items, err = listOpenCodeSessions(ctx, int(min(*limit, 500)))
	case "muse":
		items, err = b.listMuseSessions(ctx, binary, int(min(*limit, 500)))
	case "amp":
		items, err = b.listAmpSessions(ctx, binary, int(min(*limit, 500)))
	case "codex":
		items, err = b.listCodexSessions(ctx, binary, int(min(*limit, 500)))
	case "copilot":
		items, err = listCopilotSessions(ctx)
	case "claude":
		items, err = listClaudeSessions(ctx, int(min(*limit, 500)))
	case "pi", "ohMyPi":
		items, err = listPiFiles(ctx, provider)
	case "cursor", "devin", "fx", "goose", "droid":
		var unsupported bool
		items, unsupported, err = b.acpSessions(ctx, binary, provider, resumeDirectory(""), int(min(*limit, 500)), nil)
		if unsupported {
			return sessionCatalogReply("unsupported", nil)
		}
	case "kimi", "grok":
		items, err = listFileCatalog(ctx, provider)
	default:
		return nil, errors.New("native session discovery is unavailable for this provider")
	}
	if err != nil {
		return nil, err
	}
	// Native catalogs cap by recency before the daemon sorts ties and
	// removes already imported cursors.
	sort.SliceStable(items, func(i, j int) bool { return items[i].Updated > items[j].Updated })
	items = items[:min(len(items), int(min(*limit, 500)))]
	sort.SliceStable(items, func(i, j int) bool {
		if items[i].Updated != items[j].Updated {
			return items[i].Updated > items[j].Updated
		}
		return items[i].Title < items[j].Title
	})
	if b.Sessions != nil {
		imported := b.Sessions.ImportedProviderIDs(provider)
		key := "sessionId"
		if provider == "codex" || provider == "amp" {
			key = "threadId"
		}
		items = slices.DeleteFunc(items, func(item nativeSessionSummary) bool { return imported[item.Cursor[key]] })
	}
	for i := range items {
		info, err := os.Stat(items[i].CWD)
		items[i].Missing = err != nil || !info.IsDir()
	}
	return sessionCatalogReply("ready", items)
}

func scanNativeLines(ctx context.Context, reader io.Reader, visit func([]byte)) error {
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

type nativeEvent struct {
	keepFirstTimestamp bool
	separateMessage    bool
	role, text         string
	resume             *string
	prompt             bool
	at                 uint64
}

// Claude, Copilot and Amp retain completed turn markers for the entire
// session, but expose messages only from the last 100 turns.
func (h *nativeHistory) applyCompleted(n nativeEvent, turns int) error {
	if n.prompt {
		uid, err := runtimeUUID()
		if err != nil {
			return err
		}
		h.Turns = append(h.Turns, nativeTurn{ID: uid, Number: len(h.Turns) + 1, Status: "completed", Started: true, Start: n.at, End: &n.at})
	}
	if len(h.Turns) == 0 {
		return nil
	}
	t := &h.Turns[len(h.Turns)-1]
	if n.resume != nil {
		t.ResumeAt = n.resume
	}
	end := max(*t.End, n.at)
	t.End = &end
	if len(h.Turns) <= turns-100 || n.text == "" {
		return nil
	}
	if n.role == "assistant" && !n.separateMessage && len(h.Messages) > 0 {
		prev := &h.Messages[len(h.Messages)-1]
		if prev.TurnID != nil && *prev.TurnID == t.ID && prev.Role == "assistant" {
			prev.Content += "\n\n" + n.text
			if !n.keepFirstTimestamp {
				prev.Created = max(prev.Created, n.at)
			}
			return nil
		}
	}
	uid, err := runtimeUUID()
	if err != nil {
		return err
	}
	h.Messages = append(h.Messages, nativeMessage{ID: uid, TurnID: &t.ID, Role: n.role, Content: n.text, Created: n.at})
	return nil
}

func nativePromptTitle(prompt string) string {
	words := strings.Fields(prompt)
	title := strings.Join(words[:min(7, len(words))], " ")
	if runes := []rune(title); len(runes) > 54 {
		return string(runes[:53]) + "…"
	}
	return title
}

func (h *nativeHistory) retainRecent() {
	if len(h.Turns) <= 100 {
		return
	}
	keep := map[string]bool{}
	for _, turn := range h.Turns[len(h.Turns)-100:] {
		keep[turn.ID] = true
	}
	h.Messages = slices.DeleteFunc(h.Messages, func(m nativeMessage) bool { return m.TurnID != nil && !keep[*m.TurnID] })
}
