package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type AgentSearchBackend struct {
	DB           *sql.DB
	Sessions     *storage.LiveSessions
	ToolsEnabled func() bool
	Fallback     transport.RequestBackend
}
type agentSearchHit struct {
	TaskID    string `json:"taskId"`
	Title     string `json:"title"`
	Project   string `json:"project"`
	Provider  string `json:"provider"`
	Status    string `json:"status"`
	UpdatedAt uint64 `json:"updatedAt"`
	Source    string `json:"source"`
	MessageID string `json:"messageId"`
	Snippet   string `json:"snippet"`
}
type agentSearchCandidate struct {
	hit                        agentSearchHit
	score                      int64
	created, position, updated int64
	rank                       int
}

func searchWholeTerm(text, term string) int {
	if term == "" {
		return 0
	}
	offset := 0
	word := func(r rune) bool { return unicode.IsLetter(r) || unicode.IsNumber(r) || r == '_' }
	for offset < len(text) {
		at := strings.Index(text[offset:], term)
		if at < 0 {
			break
		}
		start := offset + at
		end := start + len(term)
		before, after := false, false
		if start > 0 {
			r, _ := utf8.DecodeLastRuneInString(text[:start])
			before = word(r)
		}
		if end < len(text) {
			r, _ := utf8.DecodeRuneInString(text[end:])
			after = word(r)
		}
		if !before && !after {
			return start
		}
		_, size := utf8.DecodeRuneInString(text[start:])
		if size < 1 {
			break
		}
		offset = start + size
	}
	return -1
}
func searchSnippet(text string, q agentSearchQuery, whole bool) string {
	normalized := strings.Join(strings.Fields(text), " ")
	lower := asciiSearchLower(normalized)
	phrase := asciiSearchLower(q.text)
	at := -1
	if whole {
		at = searchWholeTerm(lower, phrase)
		if at < 0 {
			for _, term := range q.terms {
				p := searchWholeTerm(lower, term)
				if p >= 0 && (at < 0 || p < at) {
					at = p
				}
			}
		}
	}
	if at < 0 {
		at = strings.Index(lower, phrase)
	}
	if at < 0 {
		for _, term := range q.terms {
			p := strings.Index(lower, term)
			if p >= 0 && (at < 0 || p < at) {
				at = p
			}
		}
	}
	if at < 0 {
		at = 0
	}
	chars := []rune(normalized)
	if len(chars) <= 240 {
		return normalized
	}
	match := utf8.RuneCountInString(normalized[:at])
	start := match - 72
	if start < 0 {
		start = 0
	}
	if max := len(chars) - 236; start > max {
		start = max
	}
	end := start + 236
	if end > len(chars) {
		end = len(chars)
	}
	result := string(chars[start:end])
	if start > 0 {
		result = "…" + result
	}
	if end < len(chars) {
		result += "…"
	}
	return result
}
func candidateBetter(a, b agentSearchCandidate) bool {
	if a.score != b.score {
		return a.score > b.score
	}
	if a.rank != b.rank {
		return a.rank < b.rank
	}
	if a.created != b.created {
		return a.created > b.created
	}
	return a.position > b.position
}

func (b *AgentSearchBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "agentSearchSessions" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "query", "lastTurns")
	if err != nil {
		return nil, err
	}
	var query *string
	if json.Unmarshal(fields["query"], &query) != nil || query == nil {
		return nil, errors.New("invalid task search query")
	}
	var last *uint64
	if raw, ok := fields["lastTurns"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		if json.Unmarshal(raw, &last) != nil || last == nil {
			return nil, errors.New("invalid last turns")
		}
	}
	if b.ToolsEnabled == nil || !b.ToolsEnabled() {
		return nil, errors.New("agent tools are disabled")
	}
	if b.DB == nil || b.Sessions == nil {
		return nil, errors.New("task search is unavailable")
	}
	caller := agent
	if caller == "" {
		caller = request.SessionID
	}
	caller, err = wireuuid.Normalize(caller)
	if err != nil || caller == nilTask {
		return nil, errors.New("task search needs a calling task to scope to")
	}
	projects, entries := b.Sessions.CatalogSnapshot()
	sessions := make(map[string]map[string]json.RawMessage, len(entries))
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
	var callerManaged bool
	_ = json.Unmarshal(callerRow["boss_managed"], &callerManaged)
	if callerManaged {
		return nil, errors.New("fixture does not support Boss-managed search authority")
	}
	var projectID string
	_ = json.Unmarshal(callerRow["project_id"], &projectID)
	q := parseAgentSearch(*query)
	hits := []agentSearchHit{}
	if q.blank() {
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentSessionSearch", "hits": hits}})
	}
	for _, filter := range q.projects {
		resolved := ""
		if id, e := wireuuid.Normalize(filter); e == nil {
			for _, p := range projects {
				if p.ID == id {
					resolved = id
					break
				}
			}
		} else {
			for _, p := range projects {
				if asciiSearchLower(p.Name) == asciiSearchLower(filter) {
					resolved = p.ID
					break
				}
			}
		}
		if resolved != projectID {
			return nil, fmt.Errorf("project `%s` is not this task's project", filter)
		}
	}
	allowed := []string{}
	for id, row := range sessions {
		var project, status string
		var managed bool
		_ = json.Unmarshal(row["project_id"], &project)
		_ = json.Unmarshal(row["status"], &status)
		_ = json.Unmarshal(row["boss_managed"], &managed)
		if project != projectID || managed {
			continue
		}
		if len(q.statuses) > 0 {
			found := false
			for _, s := range q.statuses {
				if s == status {
					found = true
					break
				}
			}
			if !found {
				continue
			}
		}
		allowed = append(allowed, id)
	}
	limit := uint64(20)
	if q.limit != nil {
		limit = *q.limit
	}
	if limit == 0 || len(allowed) == 0 {
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentSessionSearch", "hits": hits}})
	}
	candidates, err := searchAgentMessages(ctx, b.DB, q, allowed, last)
	if err != nil {
		return nil, err
	}
	// Do not return content authorized by a catalog snapshot that changed
	// while SQLite was scanning. Recheck both the caller and every result.
	projects, entries = b.Sessions.CatalogSnapshot()
	current := make(map[string]map[string]json.RawMessage, len(entries))
	for _, entry := range entries {
		var id string
		if json.Unmarshal(entry.Projection["id"], &id) == nil {
			current[id] = entry.Projection
		}
	}
	inScope := func(row map[string]json.RawMessage) bool {
		if row == nil {
			return false
		}
		var project string
		var managed bool
		_ = json.Unmarshal(row["project_id"], &project)
		_ = json.Unmarshal(row["boss_managed"], &managed)
		return project == projectID && !managed
	}
	if !inScope(current[caller]) {
		return nil, errors.New("task search scope changed")
	}
	for _, candidate := range candidates {
		if !inScope(current[candidate.hit.TaskID]) {
			return nil, errors.New("task search scope changed")
		}
	}
	sessions = current
	sort.Slice(candidates, func(i, j int) bool {
		a, c := candidates[i], candidates[j]
		if a.score != c.score {
			return a.score > c.score
		}
		if a.rank != c.rank {
			return a.rank < c.rank
		}
		if a.updated != c.updated {
			return a.updated > c.updated
		}
		return a.hit.TaskID < c.hit.TaskID
	})
	projectNames := map[string]string{}
	for _, p := range projects {
		projectNames[p.ID] = p.Name
	}
	for _, c := range candidates {
		row := sessions[c.hit.TaskID]
		if row == nil {
			continue
		}
		var title, provider, status string
		var updated uint64
		var auto *string
		_ = json.Unmarshal(row["title"], &title)
		_ = json.Unmarshal(row["auto_title"], &auto)
		_ = json.Unmarshal(row["provider"], &provider)
		_ = json.Unmarshal(row["status"], &status)
		_ = json.Unmarshal(row["updated_at"], &updated)
		if title == "New task" || strings.TrimSpace(title) == "" {
			title = "New task"
			if auto != nil && strings.TrimSpace(*auto) != "" {
				title = *auto
			}
		}
		c.hit.Title = title
		c.hit.Provider = provider
		c.hit.Status = status
		c.hit.UpdatedAt = updated
		c.hit.Project = projectNames[projectID]
		hits = append(hits, c.hit)
		if uint64(len(hits)) >= limit {
			break
		}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentSessionSearch", "hits": hits}})
}

func searchAgentMessages(ctx context.Context, db *sql.DB, q agentSearchQuery, allowed []string, last *uint64) ([]agentSearchCandidate, error) {
	ids, _ := json.Marshal(allowed)
	terms := q.terms
	if terms == nil {
		terms = []string{}
	}
	encodedTerms, _ := json.Marshal(terms)
	turnCTE, turnJoin := "", ""
	turns := int64(0)
	if last != nil {
		turns = math.MaxInt64
		if *last <= math.MaxInt64 {
			turns = int64(*last)
		}
		turnCTE = `recent_turns AS (SELECT session_id,turn_id FROM (SELECT session_id,turn_id,ROW_NUMBER() OVER (PARTITION BY session_id ORDER BY MAX(position) DESC) AS turn_rank FROM messages WHERE turn_id IS NOT NULL AND session_id IN (SELECT value FROM json_each(?1)) GROUP BY session_id,turn_id) WHERE turn_rank <= ?4), `
		turnJoin = `INNER JOIN recent_turns ON recent_turns.session_id=m.session_id AND recent_turns.turn_id=m.turn_id`
	}
	archive := "s.archived_at IS NULL"
	if q.scope == "archived" {
		archive = "s.archived_at IS NOT NULL"
	} else if q.scope == "any" {
		archive = "1"
	}
	statement := `WITH ` + turnCTE + `matched AS (SELECT m.session_id,m.id,m.role,m.content,m.created_at,m.position,s.updated_at,CASE WHEN ?3='' THEN 0 ELSE CASE WHEN lower(trim(m.content))=lower(?3) THEN 2000000 WHEN instr(lower(m.content),lower(?3))>0 THEN 1000000 ELSE 0 END + COALESCE((SELECT 100000/(1+MAX(instr(lower(m.content),lower(term.value))+length(term.value))-MIN(instr(lower(m.content),lower(term.value)))) FROM json_each(?2) AS term),0) END AS score FROM messages m INNER JOIN sessions s ON s.id=m.session_id ` + turnJoin + ` WHERE m.streaming=0 AND ` + archive + ` AND m.session_id IN (SELECT value FROM json_each(?1)) AND m.role IN ('user','assistant') AND m.hidden=0 AND m.notice IS NULL AND NOT EXISTS (SELECT 1 FROM json_each(?2) AS term WHERE instr(lower(m.content),lower(term.value))=0)) SELECT session_id,id,role,content,created_at,position,updated_at,score FROM matched`
	args := []any{string(ids), string(encodedTerms), q.text}
	if last != nil {
		args = append(args, turns)
	}
	rows, err := db.QueryContext(ctx, statement, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	best := map[string]agentSearchCandidate{}
	for rows.Next() {
		var task, message, role, content string
		var created, position, updated, score int64
		if err = rows.Scan(&task, &message, &role, &content, &created, &position, &updated, &score); err != nil {
			return nil, err
		}
		task, err = wireuuid.Normalize(task)
		if err != nil {
			continue
		}
		message, err = wireuuid.Normalize(message)
		if err != nil {
			continue
		}
		whole := q.text != ""
		if whole {
			lower := asciiSearchLower(content)
			for _, term := range q.terms {
				if searchWholeTerm(lower, term) < 0 {
					whole = false
					break
				}
			}
			if whole {
				score += 3000000
			}
		}
		rank := 1
		if role == "user" {
			rank = 0
		}
		candidate := agentSearchCandidate{hit: agentSearchHit{TaskID: task, MessageID: message, Source: role, Snippet: searchSnippet(content, q, whole)}, score: score, created: created, position: position, updated: updated, rank: rank}
		if old, ok := best[task]; !ok || candidateBetter(candidate, old) {
			best[task] = candidate
		}
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	out := make([]agentSearchCandidate, 0, len(best))
	for _, candidate := range best {
		out = append(out, candidate)
	}
	return out, nil
}
