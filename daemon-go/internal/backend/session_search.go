package backend

import (
	"context"
	"encoding/json"
	"errors"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type sessionMessageMatch struct {
	SessionID string `json:"session_id"`
	MessageID string `json:"message_id"`
	Source    string `json:"source"`
	Snippet   string `json:"snippet"`
	Relevance int64  `json:"relevance"`
	Updated   int64  `json:"session_updated_at"`
}

func searchProject(projects []storage.Project, filter string) string {
	id, err := wireuuid.Normalize(filter)
	for _, p := range projects {
		if (err == nil && p.ID == id) || (err != nil && asciiSearchLower(p.Name) == asciiSearchLower(filter)) {
			return p.ID
		}
	}
	return ""
}

// Apply client visibility and live project/status filters before selecting
// each session's best passage and limiting the combined results.
func sessionSearchIDs(projects []storage.Project, entries []storage.SessionListEntry, q agentSearchQuery, visible map[string]bool) []string {
	selected := map[string]bool{}
	for _, filter := range q.projects {
		if id := searchProject(projects, filter); id != "" {
			selected[id] = true
		}
	}
	allowed := []string{}
	for _, entry := range entries {
		var id, project, status string
		if json.Unmarshal(entry.Projection["id"], &id) != nil || (visible != nil && !visible[id]) {
			continue
		}
		if len(q.projects) > 0 && (json.Unmarshal(entry.Projection["project_id"], &project) != nil || !selected[project]) {
			continue
		}
		if len(q.statuses) > 0 && (json.Unmarshal(entry.Projection["status"], &status) != nil || !slices.Contains(q.statuses, status)) {
			continue
		}
		allowed = append(allowed, id)
	}
	return allowed
}

func (b *AgentSearchBackend) desktopSearch(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "query", "limit", "scope", "sessionIds")
	if err != nil {
		return nil, err
	}
	var query *string
	var limit *uint64
	if json.Unmarshal(fields["query"], &query) != nil || query == nil || json.Unmarshal(fields["limit"], &limit) != nil || limit == nil {
		return nil, errors.New("invalid session search query or limit")
	}
	scope := "active"
	if value, ok := fields["scope"]; ok {
		scope = ""
		if json.Unmarshal(value, &scope) != nil || (scope != "active" && scope != "archived" && scope != "any") {
			return nil, errors.New("invalid session search scope")
		}
	}
	var visible map[string]bool
	if value, ok := fields["sessionIds"]; ok {
		var ids []string
		if json.Unmarshal(value, &ids) != nil {
			return nil, errors.New("invalid session search IDs")
		}
		if ids != nil {
			visible = make(map[string]bool, len(ids))
			for _, rawID := range ids {
				id, err := wireuuid.Normalize(rawID)
				if err != nil {
					return nil, err
				}
				visible[id] = true
			}
		}
	}
	q := parseAgentSearch(*query)
	if q.limit != nil {
		limit = q.limit
	}
	matches := []sessionMessageMatch{}
	if !q.blank() && *limit != 0 && (visible == nil || len(visible) > 0) {
		if b.DB == nil || b.Sessions == nil {
			return nil, errors.New("session search unavailable")
		}
		if q.scope == "" {
			q.scope = scope
		}
		projects, entries := b.Sessions.CatalogSnapshot()
		allowed := sessionSearchIDs(projects, entries, q, visible)
		if len(allowed) > 0 {
			candidates, err := searchAgentMessages(ctx, b.DB, q, allowed, nil)
			if err != nil {
				return nil, err
			}
			for _, c := range candidates {
				matches = append(matches, sessionMessageMatch{c.hit.TaskID, c.hit.MessageID, c.hit.Source, c.hit.Snippet, c.score, c.updated})
				if uint64(len(matches)) >= *limit {
					break
				}
			}
		}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sessionMessageMatches", "matches": matches}})
}
