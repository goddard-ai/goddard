// Package usage derives local provider usage from Claude and Codex transcripts.
package usage

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"math"
	"os"
	"strings"
	"time"
	"unicode/utf8"
)

type totals struct {
	Input     uint64 `json:"uncachedInput"`
	Cached    uint64 `json:"cachedInput"`
	Creation  uint64 `json:"cacheCreation"`
	Output    uint64 `json:"output"`
	Reasoning uint64 `json:"reasoning"`
}

func (t totals) total() uint64 { return t.Input + t.Cached + t.Creation + t.Output }

type record struct {
	provider, model, session, cwd, key string
	at                                 time.Time
	tokens                             totals
	cost                               *float64
}

type object = map[string]any

func nested(m object, fields ...string) object {
	for _, k := range fields {
		m, _ = m[k].(object)
	}
	return m
}

func str(m object, k string) string { s, _ := m[k].(string); return s }

func count(m object, k string) uint64 {
	v, _ := m[k].(float64)
	if v <= 0 {
		return 0
	}
	if v >= math.MaxUint64 {
		return math.MaxUint64
	}
	return uint64(v)
}

func claudeRecord(line object) (record, bool) {
	msg := nested(line, "message")
	u := nested(msg, "usage")
	at, err := time.Parse(time.RFC3339Nano, str(line, "timestamp"))
	if err != nil || line["type"] != "assistant" || u == nil || str(msg, "model") == "" {
		return record{}, false
	}
	r := record{provider: "claude", model: str(msg, "model"), session: str(line, "sessionId"), cwd: str(line, "cwd"), at: at,
		tokens: totals{Input: count(u, "input_tokens"), Cached: count(u, "cache_read_input_tokens"), Creation: count(u, "cache_creation_input_tokens"), Output: count(u, "output_tokens")}}
	id, hasID := msg["id"].(string)
	req, hasReq := line["requestId"].(string)
	if hasID || hasReq {
		r.key = id + ":" + req
	}
	if cost, ok := line["costUSD"].(float64); ok {
		r.cost = &cost
	}
	return r, true
}

type codexState struct {
	model, session, cwd, signature string
	seenMeta, awaiting, suppress   bool
	anchor                         time.Time
}

// A fork can replay its ancestor's transcript between two child headers.
// Older transcripts omit the second header and resume after a time gap.
func (s *codexState) meta(p object, at time.Time) {
	id, exists := p["id"]
	if !exists {
		id = p["session_id"]
	}
	name, valid := id.(string)
	if !s.seenMeta {
		s.seenMeta = true
		s.session = name
		s.cwd = str(p, "cwd")
		_, fork := p["forked_from_id"].(string)
		_, spawn := nested(p, "source", "subagent", "thread_spawn")["parent_thread_id"].(string)
		s.awaiting = fork || spawn
		s.anchor = at
	} else if (s.awaiting || s.suppress) && valid {
		if name == s.session {
			s.awaiting = false
			s.suppress = false
			return
		}
		if !at.IsZero() {
			s.anchor = at
		}
		if !s.anchor.IsZero() {
			s.awaiting = false
			s.suppress = true
		}
	}
}

func (s *codexState) parse(line object) (record, bool) {
	p := nested(line, "payload")
	if p == nil {
		return record{}, false
	}
	at, err := time.Parse(time.RFC3339Nano, str(line, "timestamp"))
	switch line["type"] {
	case "session_meta":
		s.meta(p, at)
		return record{}, false
	case "turn_context":
		if v, ok := p["model"].(string); ok {
			s.model = v
		}
		if v, ok := p["cwd"].(string); ok {
			s.cwd = v
		}
		return record{}, false
	}
	u := nested(p, "info", "last_token_usage")
	if p["type"] != "token_count" || u == nil || err != nil || s.model == "" {
		return record{}, false
	}
	sig, _ := json.Marshal(u)
	if s.signature == string(sig) {
		return record{}, false
	}
	s.signature = string(sig)
	if s.suppress {
		if at.UnixMilli()-s.anchor.UnixMilli() < 1000 {
			s.anchor = at
			return record{}, false
		}
		s.suppress = false
	}
	t := totals{Cached: count(u, "cached_input_tokens"), Creation: count(u, "cache_write_input_tokens"), Output: count(u, "output_tokens")}
	t.Reasoning = min(t.Output, count(u, "reasoning_output_tokens"))
	raw := count(u, "input_tokens")
	if raw > t.Cached && raw-t.Cached > t.Creation {
		t.Input = raw - t.Cached - t.Creation
	}
	if t.total() == 0 {
		return record{}, false
	}
	s.awaiting = false
	return record{provider: "codex", model: s.model, session: s.session, cwd: s.cwd, at: at, tokens: t}, true
}

func readTranscript(ctx context.Context, path, provider string) ([]record, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	reader := bufio.NewReader(f)
	var state codexState
	var records []record
	seen := map[string]bool{}
	for {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		line, err := reader.ReadString('\n')
		if err != nil && err != io.EOF {
			return nil, err
		}
		if line == "" && err == io.EOF {
			return records, nil
		}
		if !utf8.ValidString(line) {
			return nil, errors.New("invalid UTF-8 transcript")
		}
		if provider == "claude" {
			if !strings.Contains(line, `"usage"`) {
				continue
			}
		} else if !strings.Contains(line, `"token_count"`) && !strings.Contains(line, `"session_meta"`) && !strings.Contains(line, `"turn_context"`) {
			continue
		}
		var fields object
		if json.Unmarshal([]byte(line), &fields) != nil {
			continue
		}
		var r record
		var ok bool
		if provider == "claude" {
			r, ok = claudeRecord(fields)
		} else {
			r, ok = state.parse(fields)
		}
		if !ok || seen[r.key] {
			continue
		}
		if r.key != "" {
			seen[r.key] = true
		}
		records = append(records, r)
	}
}
