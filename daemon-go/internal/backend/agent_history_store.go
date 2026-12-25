package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"math"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// historyMessage is a single source's best retained passage and its evidence.
type historyMessage struct {
	SessionID       string   `json:"sessionId"`
	MessageID       string   `json:"messageId"`
	Source          string   `json:"source"`
	CreatedAt       uint64   `json:"createdAt"`
	SentByTask      *string  `json:"sentByTask"`
	Excerpt         string   `json:"excerpt"`
	ExcerptMatched  bool     `json:"excerptMatched"`
	MatchedTerms    []string `json:"matchedTerms"`
	MatchedMessages uint64   `json:"matchedMessages"`
	TitleMatched    bool     `json:"titleMatched"`
	Score           uint64   `json:"score"`
}

// searchHistoryMessages scans only a caller-supplied, already authorized corpus.
// The caller must resolve permissions before calling this function.
func searchHistoryMessages(ctx context.Context, db *sql.DB, terms []string, after, before *uint64, limit, offset uint64, ids []string) ([]historyMessage, uint64, error) {
	result := []historyMessage{}
	if limit == 0 || len(ids) == 0 {
		return result, 0, nil
	}
	if terms == nil {
		terms = []string{}
	}
	idsJSON, _ := json.Marshal(ids)
	termsJSON, _ := json.Marshal(terms)
	bound := func(n uint64) int64 {
		if n > math.MaxInt64 {
			return math.MaxInt64
		}
		return int64(n)
	}
	var a, b any
	// Rust casts date bounds to i64, including the wrapping behavior for large values.
	if after != nil {
		a = int64(*after)
	}
	if before != nil {
		b = int64(*before)
	}
	const query = `WITH scored AS MATERIALIZED (
 SELECT m.session_id,m.id AS message_id,m.role,m.created_at,m.position,m.sent_by_task,s.title,s.auto_title,s.updated_at AS session_updated_at,
 (SELECT count(*) FROM json_each(?2) t WHERE instr(lower(m.content),lower(t.value))>0) AS content_score,
 (SELECT count(*) FROM json_each(?2) t WHERE instr(lower(s.title),lower(t.value))>0 OR instr(lower(COALESCE(s.auto_title,'')),lower(t.value))>0) AS title_score
 FROM messages m JOIN sessions s ON s.id=m.session_id
 WHERE m.streaming=0 AND m.role IN ('user','assistant') AND m.hidden=0 AND m.notice IS NULL
 AND m.session_id IN (SELECT value FROM json_each(?1)) AND (?3 IS NULL OR m.created_at>=?3) AND (?4 IS NULL OR m.created_at<?4)
 ), winners AS MATERIALIZED (
 SELECT *,COUNT(*) OVER () AS total_sources FROM (
 SELECT scored.*,ROW_NUMBER() OVER (PARTITION BY session_id ORDER BY content_score DESC,CASE role WHEN 'user' THEN 0 ELSE 1 END,created_at DESC,position DESC) AS pick,
 SUM(CASE WHEN content_score>0 THEN 1 ELSE 0 END) OVER (PARTITION BY session_id) AS matched_messages
 FROM scored WHERE json_array_length(?2)=0 OR content_score>0 OR title_score>0
 ) ranked WHERE pick=1 ORDER BY (content_score+title_score) DESC,content_score DESC,session_updated_at DESC,session_id LIMIT ?5 OFFSET ?6
 ) SELECT w.session_id,w.message_id,w.role,m.content,w.created_at,w.sent_by_task,w.title,w.auto_title,w.content_score,w.title_score,w.matched_messages,w.total_sources
 FROM winners w JOIN messages m ON m.id=w.message_id ORDER BY (w.content_score+w.title_score) DESC,w.content_score DESC,w.session_updated_at DESC,w.session_id`
	rows, err := db.QueryContext(ctx, query, string(idsJSON), string(termsJSON), a, b, bound(limit), bound(offset))
	if err != nil {
		return nil, 0, err
	}
	defer rows.Close()
	var total uint64
	for rows.Next() {
		var row historyMessage
		var content, title string
		var sender, auto sql.NullString
		var created, contentScore, titleScore, matched, count int64
		if err = rows.Scan(&row.SessionID, &row.MessageID, &row.Source, &content, &created, &sender, &title, &auto, &contentScore, &titleScore, &matched, &count); err != nil {
			return nil, 0, err
		}
		row.SessionID, err = wireuuid.Normalize(row.SessionID)
		if err != nil {
			continue
		}
		row.MessageID, err = wireuuid.Normalize(row.MessageID)
		if err != nil {
			continue
		}
		if count > 0 {
			total = uint64(count)
		}
		if created > 0 {
			row.CreatedAt = uint64(created)
		}
		if matched > 0 {
			row.MatchedMessages = uint64(matched)
		}
		if sender.Valid {
			if id, e := wireuuid.Normalize(sender.String); e == nil {
				row.SentByTask = &id
			}
		}
		row.ExcerptMatched = contentScore > 0
		row.TitleMatched = titleScore > 0
		row.Score = uint64(contentScore + titleScore)
		matchText := title + " " + auto.String
		if row.ExcerptMatched {
			matchText = content
		}
		matchText = strings.ToLower(matchText)
		row.MatchedTerms = []string{}
		for _, term := range terms {
			if strings.Contains(matchText, term) {
				row.MatchedTerms = append(row.MatchedTerms, term)
			}
		}
		row.Excerpt = historySnippet(content, terms)
		result = append(result, row)
	}
	if err = rows.Err(); err != nil {
		return nil, 0, err
	}
	return result, total, nil
}

func historySnippet(content string, terms []string) string {
	normalized := strings.Join(strings.Fields(content), " ")
	chars := []rune(normalized)
	if len(chars) <= 240 {
		return normalized
	}
	lowered := strings.ToLower(normalized)
	at := -1
	for _, term := range terms {
		p := strings.Index(lowered, term)
		if p >= 0 && (at < 0 || p < at) {
			at = p
		}
	}
	match := 0
	if at > 0 {
		match = utf8.RuneCountInString(lowered[:at])
	}
	start := match - 72
	if start < 0 {
		start = 0
	}
	if max := len(chars) - 236; start > max {
		start = max
	}
	end := start + 236
	result := string(chars[start:end])
	if start > 0 {
		result = "…" + result
	}
	if end < len(chars) {
		result += "…"
	}
	return result
}
