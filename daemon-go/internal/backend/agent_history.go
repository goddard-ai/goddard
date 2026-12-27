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
	return b.search(ctx, request.Command, agent, request.SessionID, false)
}

func (b *AgentHistoryBackend) search(ctx context.Context, raw json.RawMessage, agent, sessionID string, bossOperation bool) (json.RawMessage, error) {
	names := []string{"type", "query", "project", "person", "after", "before", "kind", "limit", "offset"}
	var fields map[string]json.RawMessage
	var err error
	if bossOperation {
		fields, err = bossOperationFields(raw, names...)
	} else {
		fields, err = exactObject(raw, names...)
	}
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
	if b.DB == nil || b.Sessions == nil {
		return nil, errors.New("history search is unavailable")
	}
	caller := agent
	if caller == "" && !bossOperation {
		caller = sessionID
	}
	if caller != "" || !bossOperation {
		caller, err = wireuuid.Normalize(caller)
		if err != nil || caller == nilTask {
			return nil, errors.New("history search needs a calling task to scope to")
		}
	}
	scope := func() (historyScope, error) {
		return b.historyScope(ctx, caller, agent != "", bossOperation, project, person, filterKind)
	}
	initial, err := scope()
	if err != nil {
		return nil, err
	}
	ids := make([]string, 0, len(initial.allowed))
	scanned := map[string]bool{}
	for id := range initial.allowed {
		ids = append(ids, id)
		scanned[initial.kinds[id]] = true
	}
	rows, total, err := searchHistoryMessages(ctx, b.DB, terms, after, before, limit, offset, ids)
	if err != nil {
		return nil, err
	}
	current, err := scope()
	if err != nil {
		return nil, err
	}
	// Recheck every scanned identity, including records contributing only to totals.
	for _, id := range ids {
		if current.sessions[id] != nil && !current.allowed[id] {
			return nil, errors.New("history search scope changed")
		}
	}
	gone := 0
	hits := []map[string]any{}
	for _, row := range rows {
		state := current.sessions[row.SessionID]
		if state == nil {
			gone++
			continue
		}
		var projectID string
		_ = json.Unmarshal(state["project_id"], &projectID)
		var status string
		var created, updated uint64
		var archived *uint64
		_ = json.Unmarshal(state["status"], &status)
		_ = json.Unmarshal(state["created_at"], &created)
		_ = json.Unmarshal(state["updated_at"], &updated)
		_ = json.Unmarshal(state["archived_at"], &archived)
		hit := map[string]any{"taskId": row.SessionID, "kind": current.kinds[row.SessionID], "title": historyTitle(state),
			"project": current.projects[projectID], "status": status, "archived": archived != nil,
			"createdAt": created, "updatedAt": updated,
			"messageId": row.MessageID, "role": row.Source,
			"excerpt": row.Excerpt, "excerptMatched": row.ExcerptMatched, "excerptAt": row.CreatedAt,
			"matchedTerms": row.MatchedTerms, "titleMatched": row.TitleMatched, "matchedMessages": row.MatchedMessages,
		}
		current.addIdentity(hit, row)
		hits = append(hits, hit)
	}
	notes := []string{"archived records are purged about 30 days after archiving; purged or never-retained records cannot appear"}
	if dropped {
		notes = append(notes, "the query kept its first 24 terms; later terms were dropped")
	}
	if initial.excluded > 0 {
		notes = append(notes, fmt.Sprintf("%d records inside the requested scope are outside this credential's access and were not searched", initial.excluded))
	}
	if person != nil && initial.personMatches > 1 {
		notes = append(notes, fmt.Sprintf("person `%s` matched %d identities — their records are combined", *person, initial.personMatches))
	}
	if gone > 0 {
		notes = append(notes, fmt.Sprintf("%d matched records left the live list while the search ran", gone))
	}
	kinds := []string{}
	for _, kind := range []string{"task", "employee", "boss", "plan"} {
		if scanned[kind] {
			kinds = append(kinds, kind)
		}
	}
	returned := uint64(len(hits))
	truncated := offset+returned < total
	coverage := map[string]any{"scope": initial.description, "includesArchived": true, "kinds": kinds,
		"sourcesScanned": len(ids), "sourcesMatched": total,
		"returned": returned, "truncated": truncated,
		"excludedByAccess": initial.excluded, "notes": notes,
	}
	if truncated {
		coverage["nextOffset"] = offset + returned
	}
	result := map[string]any{"query": *query, "hits": hits, "coverage": coverage}
	payload := map[string]any{"type": "agentHistorySearch", "result": result}
	if bossOperation {
		payload = map[string]any{"type": "boss", "result": map[string]any{"type": "historySearch", "result": result}}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": payload})
}
