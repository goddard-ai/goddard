package backend

import (
	"strconv"
	"strings"
	"unicode"
)

type agentSearchQuery struct {
	text                      string
	terms, projects, statuses []string
	scope                     string
	limit                     *uint64
}

func asciiSearchLower(s string) string {
	var b strings.Builder
	for _, r := range s {
		if r >= 'A' && r <= 'Z' {
			r += 'a' - 'A'
		}
		b.WriteRune(r)
	}
	return b.String()
}
func unquoteSearch(s string) string {
	if strings.HasPrefix(s, `"`) {
		s = strings.TrimPrefix(s, `"`)
		s = strings.TrimSuffix(s, `"`)
	}
	return s
}
func searchTokens(query string) []string {
	var tokens []string
	r := []rune(query)
	for i := 0; i < len(r); {
		for i < len(r) && unicode.IsSpace(r[i]) {
			i++
		}
		if i == len(r) {
			break
		}
		start := i
		quoted := false
		for i < len(r) {
			if r[i] == '"' {
				quoted = !quoted
			} else if unicode.IsSpace(r[i]) && !quoted {
				break
			}
			i++
		}
		tokens = append(tokens, string(r[start:i]))
	}
	return tokens
}
func parseAgentSearch(query string) agentSearchQuery {
	var out agentSearchQuery
	addStatus := func(status string) {
		for _, existing := range out.statuses {
			if existing == status {
				return
			}
		}
		out.statuses = append(out.statuses, status)
	}
	for _, raw := range searchTokens(query) {
		name, value, has := strings.Cut(raw, ":")
		valid := has && name != ""
		for _, r := range name {
			if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z') {
				valid = false
				break
			}
		}
		consumed := false
		if valid {
			value = unquoteSearch(value)
			switch asciiSearchLower(name) {
			case "project":
				if value != "" {
					out.projects = append(out.projects, value)
					consumed = true
				}
			case "status":
				switch asciiSearchLower(value) {
				case "idle", "connecting", "working", "waiting", "background", "failed":
					addStatus(asciiSearchLower(value))
					consumed = true
				case "busy":
					for _, status := range []string{"connecting", "working", "waiting", "background"} {
						addStatus(status)
					}
					consumed = true
				}
			case "archived":
				switch asciiSearchLower(value) {
				case "true":
					out.scope = "archived"
					consumed = true
				case "false":
					out.scope = "active"
					consumed = true
				case "any", "all":
					out.scope = "any"
					consumed = true
				}
			case "limit":
				if n, err := strconv.ParseUint(value, 10, 64); err == nil {
					out.limit = &n
					consumed = true
				}
			}
		}
		if consumed {
			continue
		}
		if out.text != "" {
			out.text += " "
		}
		term := strings.TrimSpace(unquoteSearch(raw))
		out.text += term
		folded := asciiSearchLower(term)
		if folded != "" {
			seen := false
			for _, old := range out.terms {
				if old == folded {
					seen = true
					break
				}
			}
			if !seen {
				out.terms = append(out.terms, folded)
			}
		}
	}
	return out
}
func (q agentSearchQuery) blank() bool {
	return q.text == "" && len(q.projects) == 0 && len(q.statuses) == 0 && q.scope == "" && q.limit == nil
}
