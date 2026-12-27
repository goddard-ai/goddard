package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Kimi and Grok publish summaries in their own stores. Discovery must not
// launch an ACP session in each historical working directory.
func listFileCatalog(ctx context.Context, provider string) ([]nativeSessionSummary, error) {
	home, _ := os.UserHomeDir()
	env, folder, file := "KIMI_CODE_HOME", ".kimi-code", "state.json"
	if provider == "grok" {
		env, folder, file = "GROK_HOME", ".grok", "summary.json"
	}
	root := os.Getenv(env)
	if root == "" {
		if home == "" {
			return nil, errors.New("provider home directory unavailable")
		}
		root = filepath.Join(home, folder)
	}
	root = filepath.Join(root, "sessions")
	workspaces, err := os.ReadDir(root)
	if err != nil && provider == "grok" && !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	var items []nativeSessionSummary
	seen := map[string]bool{}
	for _, workspace := range workspaces {
		if provider == "kimi" && !workspace.IsDir() {
			continue
		}
		dir := filepath.Join(root, workspace.Name())
		entries, _ := os.ReadDir(dir)
		for _, entry := range entries {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			if provider == "kimi" && !entry.IsDir() {
				continue
			}
			path := filepath.Join(dir, entry.Name(), file)
			info, err := os.Lstat(path)
			if err != nil || !info.Mode().IsRegular() {
				continue
			}
			raw, err := os.ReadFile(path)
			if err != nil {
				continue
			}
			summary, ok := fileCatalogSummary(provider, raw)
			if !ok {
				continue
			}
			id := summary.Cursor["sessionId"]
			if provider == "kimi" && seen[id] {
				continue
			}
			seen[id] = true
			items = append(items, summary)
		}
	}
	return items, ctx.Err()
}

func fileCatalogSummary(provider string, data []byte) (nativeSessionSummary, bool) {
	var item nativeSessionSummary
	var row struct {
		ID, CWD, Title, LastPrompt string
		CreatedAt, UpdatedAt       json.RawMessage
		Archived                   bool
		Info                       struct {
			ID  *string
			CWD string
		}
		Kind      string `json:"session_kind"`
		Hidden    *bool
		Generated string          `json:"generated_title"`
		Summary   string          `json:"session_summary"`
		Created   json.RawMessage `json:"created_at"`
		Updated   json.RawMessage `json:"updated_at"`
		Active    json.RawMessage `json:"last_active_at"`
	}
	if json.Unmarshal(data, &row) != nil {
		return item, false
	}
	id := strings.TrimSpace(row.ID)
	label := "Kimi"
	if provider == "grok" {
		if row.Kind == "headless" || (row.Hidden != nil && *row.Hidden) || (row.Hidden == nil && strings.HasPrefix(row.Kind, "subagent")) {
			return item, false
		}
		if row.Info.ID != nil {
			id = strings.TrimSpace(*row.Info.ID)
		}
		if _, err := wireuuid.Normalize(id); err != nil {
			return item, false
		}
		label = "Grok"
		item.CWD = row.Info.CWD
		for _, title := range []string{row.Generated, row.Summary, row.Title} {
			if item.Title = strings.TrimSpace(title); item.Title != "" {
				break
			}
		}
		item.Created = piTimestamp(row.Created)
		item.Updated = max(item.Created, piTimestamp(row.Updated), piTimestamp(row.Active))
	} else {
		if row.Archived || id == "" {
			return item, false
		}
		item.CWD = row.CWD
		for _, title := range []string{row.Title, row.LastPrompt} {
			if title = strings.TrimSpace(title); title != "" {
				first, _, _ := strings.Cut(title, "\n")
				chars := []rune(strings.TrimSuffix(first, "\r"))
				item.Title = string(chars[:min(120, len(chars))])
				break
			}
		}
		item.Created = piTimestamp(row.CreatedAt)
		item.Updated = max(item.Created, piTimestamp(row.UpdatedAt))
	}
	if !filepath.IsAbs(item.CWD) {
		return item, false
	}
	if item.Title == "" {
		item.Title = filepath.Base(item.CWD)
		if item.Title == string(filepath.Separator) {
			chars := []rune(id)
			item.Title = label + " session " + string(chars[:min(8, len(chars))])
		}
	}
	item.Cursor = map[string]string{"provider": provider, "sessionId": id}
	return item, true
}
