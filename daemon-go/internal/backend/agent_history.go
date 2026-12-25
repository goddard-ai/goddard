package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type AgentHistoryBackend struct {
	DB           *sql.DB
	Sessions     *storage.LiveSessions
	ToolsEnabled func() bool
	Fallback     transport.RequestBackend
}

func historyTerms(query string) ([]string, bool) {
	terms := []string{}
	dropped := false
	for _, raw := range searchTokens(query) {
		term := asciiSearchLower(strings.TrimSpace(unquoteSearch(raw)))
		if term == "" {
			continue
		}
		seen := false
		for _, v := range terms {
			if v == term {
				seen = true
				break
			}
		}
		if seen {
			continue
		}
		if len(terms) == 24 {
			dropped = true
			continue
		}
		terms = append(terms, term)
	}
	return terms, dropped
}
func historyBound(value *string, end bool) (*uint64, error) {
	if value == nil {
		return nil, nil
	}
	raw := strings.TrimSpace(*value)
	if raw == "" {
		return nil, errors.New("date bounds must not be empty")
	}
	if n, err := strconv.ParseUint(raw, 10, 64); err == nil {
		return &n, nil
	}
	for _, layout := range []string{"2006-01-02T15:04:05", "2006-01-02T15:04", "2006-01-02"} {
		if date, err := time.Parse(layout, raw); err == nil {
			if layout == "2006-01-02" && end {
				date = date.AddDate(0, 0, 1)
			}
			var n uint64
			if date.Unix() > 0 {
				n = uint64(date.Unix())
			}
			return &n, nil
		}
	}
	return nil, fmt.Errorf("date `%s` must be YYYY-MM-DD, YYYY-MM-DDTHH:MM[:SS], or unix seconds (UTC)", raw)
}
func historyTitle(row map[string]json.RawMessage) string {
	var title string
	var auto *string
	_ = json.Unmarshal(row["title"], &title)
	_ = json.Unmarshal(row["auto_title"], &auto)
	if title == "New task" || strings.TrimSpace(title) == "" {
		title = "New task"
		if auto != nil && strings.TrimSpace(*auto) != "" {
			title = *auto
		}
	}
	return title
}
func (b *AgentHistoryBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	head, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(head["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "agentHistorySearch" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err := exactObject(request.Command, "type", "query", "project", "person", "after", "before", "kind", "limit", "offset")
	if err != nil {
		return nil, err
	}
	var query *string
	if json.Unmarshal(fields["query"], &query) != nil || query == nil {
		return nil, errors.New("invalid history search query")
	}
	optional := func(name string) (*string, error) {
		raw, ok := fields[name]
		if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, nil
		}
		var s *string
		if json.Unmarshal(raw, &s) != nil || s == nil {
			return nil, fmt.Errorf("invalid %s", name)
		}
		return s, nil
	}
	project, err := optional("project")
	if err != nil {
		return nil, err
	}
	person, err := optional("person")
	if err != nil {
		return nil, err
	}
	afterRaw, err := optional("after")
	if err != nil {
		return nil, err
	}
	beforeRaw, err := optional("before")
	if err != nil {
		return nil, err
	}
	filterKind, err := optional("kind")
	if err != nil {
		return nil, err
	}
	if filterKind != nil && *filterKind != "task" && *filterKind != "employee" && *filterKind != "boss" && *filterKind != "plan" {
		return nil, errors.New("invalid history source kind")
	}
	limit := uint64(20)
	if raw := bytes.TrimSpace(fields["limit"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		if json.Unmarshal(raw, &limit) != nil {
			return nil, errors.New("invalid limit")
		}
	}
	if limit == 0 || limit > 100 {
		return nil, errors.New("`limit` must be between 1 and 100")
	}
	var offset uint64
	if raw := fields["offset"]; len(raw) > 0 && (bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &offset) != nil) {
		return nil, errors.New("invalid offset")
	}
	after, err := historyBound(afterRaw, false)
	if err != nil {
		return nil, err
	}
	before, err := historyBound(beforeRaw, true)
	if err != nil {
		return nil, err
	}
	if after != nil && before != nil && *before <= *after {
		return nil, errors.New("`before` must be later than `after`")
	}
	terms, dropped := historyTerms(*query)
	if len(terms) == 0 && project == nil && person == nil && filterKind == nil && after == nil && before == nil {
		return nil, errors.New("history search needs query text or at least one filter")
	}
	if b.ToolsEnabled == nil || !b.ToolsEnabled() {
		return nil, errors.New("agent tools are disabled")
	}
	if b.DB == nil || b.Sessions == nil {
		return nil, errors.New("history search is unavailable")
	}
	caller := agent
	if caller == "" {
		caller = request.SessionID
	}
	caller, err = wireuuid.Normalize(caller)
	if err != nil || caller == nilTask {
		return nil, errors.New("history search needs a calling task to scope to")
	}
	projects, entries := b.Sessions.CatalogSnapshot()
	sessions := map[string]map[string]json.RawMessage{}
	for _, entry := range entries {
		var id string
		if json.Unmarshal(entry.Projection["id"], &id) == nil {
			sessions[id] = entry.Projection
		}
	}
	callerRow := sessions[caller]
	if callerRow == nil {
		return nil, fmt.Errorf("task %s is unknown to the daemon", caller)
	}
	var own string
	var managed bool
	_ = json.Unmarshal(callerRow["project_id"], &own)
	_ = json.Unmarshal(callerRow["boss_managed"], &managed)
	if managed {
		return nil, errors.New("fixture does not support Boss-managed history authority")
	}
	name := ""
	for _, p := range projects {
		if p.ID == own {
			name = p.Name
			break
		}
	}
	if project != nil {
		resolved := ""
		if id, e := wireuuid.Normalize(*project); e == nil {
			for _, p := range projects {
				if p.ID == id {
					resolved = id
					break
				}
			}
		} else {
			for _, p := range projects {
				if asciiSearchLower(p.Name) == asciiSearchLower(*project) {
					resolved = p.ID
					break
				}
			}
		}
		if resolved != own {
			return nil, fmt.Errorf("project `%s` is not this task's project", *project)
		}
	}
	// Person and managed-record classification require the Boss roster, which
	// the experimental fixture deliberately does not own.
	if person != nil {
		return nil, errors.New("fixture does not support history person resolution")
	}
	ids := []string{}
	for id, row := range sessions {
		var p string
		var isManaged bool
		_ = json.Unmarshal(row["project_id"], &p)
		if p != own {
			continue
		}
		_ = json.Unmarshal(row["boss_managed"], &isManaged)
		planning := bytes.TrimSpace(row["planning"])
		if isManaged || len(planning) > 0 && !bytes.Equal(planning, []byte("null")) {
			return nil, errors.New("fixture does not support Boss-managed history authority")
		}
		if filterKind == nil || *filterKind == "task" {
			ids = append(ids, id)
		}
	}
	rows, total, err := searchHistoryMessages(ctx, b.DB, terms, after, before, limit, offset, ids)
	if err != nil {
		return nil, err
	}
	// Recheck scope after the scan before returning transcript content.
	_, entries = b.Sessions.CatalogSnapshot()
	current := map[string]map[string]json.RawMessage{}
	for _, entry := range entries {
		var id string
		if json.Unmarshal(entry.Projection["id"], &id) == nil {
			current[id] = entry.Projection
		}
	}
	valid := func(row map[string]json.RawMessage) bool {
		if row == nil {
			return false
		}
		var p string
		var m bool
		_ = json.Unmarshal(row["project_id"], &p)
		_ = json.Unmarshal(row["boss_managed"], &m)
		planning := bytes.TrimSpace(row["planning"])
		return p == own && !m && (len(planning) == 0 || bytes.Equal(planning, []byte("null")))
	}
	if !valid(current[caller]) {
		return nil, errors.New("history search scope changed")
	}
	hits := []map[string]any{}
	for _, row := range rows {
		state := current[row.SessionID]
		if !valid(state) {
			return nil, errors.New("history search scope changed")
		}
		var status string
		var created, updated uint64
		var archived *uint64
		_ = json.Unmarshal(state["status"], &status)
		_ = json.Unmarshal(state["created_at"], &created)
		_ = json.Unmarshal(state["updated_at"], &updated)
		_ = json.Unmarshal(state["archived_at"], &archived)
		hit := map[string]any{"taskId": row.SessionID, "kind": "task", "title": historyTitle(state), "project": name, "status": status, "archived": archived != nil, "createdAt": created, "updatedAt": updated, "messageId": row.MessageID, "role": row.Source, "excerpt": row.Excerpt, "excerptMatched": row.ExcerptMatched, "excerptAt": row.CreatedAt, "matchedTerms": row.MatchedTerms, "titleMatched": row.TitleMatched, "matchedMessages": row.MatchedMessages}
		if row.SentByTask != nil {
			if sender := current[*row.SentByTask]; sender != nil {
				hit["recordedBy"] = historyTitle(sender)
			}
		}
		hits = append(hits, hit)
	}
	notes := []string{"archived records are purged about 30 days after archiving; purged or never-retained records cannot appear"}
	if dropped {
		notes = append(notes, "the query kept its first 24 terms; later terms were dropped")
	}
	kinds := []string{}
	if len(ids) > 0 {
		kinds = append(kinds, "task")
	}
	returned := uint64(len(hits))
	truncated := offset+returned < total
	coverage := map[string]any{"scope": fmt.Sprintf("project '%s' — its task transcripts, including archived records", name), "includesArchived": true, "kinds": kinds, "sourcesScanned": len(ids), "sourcesMatched": total, "returned": returned, "truncated": truncated, "excludedByAccess": 0, "notes": notes}
	if truncated {
		coverage["nextOffset"] = offset + returned
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentHistorySearch", "result": map[string]any{"query": *query, "hits": hits, "coverage": coverage}}})
}
