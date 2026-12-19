package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"unicode"
	"unicode/utf8"
)

func codexSearchActivity(raw json.RawMessage, complete bool, state *StableProjectionState) (map[string]any, error) {
	var item map[string]any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&item) != nil || item == nil {
		return nil, errors.New("invalid Codex search activity")
	}
	title, translation := codexSearchTitle(item)
	activity := map[string]any{"source_id": nil, "kind": "search", "title": title, "detail": nil, "failed": false, "complete": complete}
	if tool, ok := item["tool"].(string); ok {
		trimmed := strings.TrimSpace(tool)
		if server, leaf, ok := strings.Cut(strings.TrimPrefix(trimmed, "mcp__"), "__"); strings.HasPrefix(trimmed, "mcp__") && ok && server != "" && leaf != "" {
			activity["mcp_server"], activity["tool_name"] = server, leaf
		} else if trimmed != "" {
			activity["tool_name"] = trimmed
		}
	}
	if server, ok := item["server"].(string); ok && strings.TrimSpace(server) != "" {
		activity["mcp_server"] = strings.TrimSpace(server)
	}
	if translation != nil {
		activity["title_i18n"] = translation
	}
	if id, ok := item["id"].(string); ok {
		activity["source_id"] = id
	}
	if detail, ok := firstString(item, "cwd", "path", "status"); ok {
		activity["detail"] = detail
	}
	status, _ := item["status"].(string)
	success, hasSuccess := item["success"].(bool)
	failed := status == "failed" || (hasSuccess && !success) || item["error"] != nil
	if exit, ok := item["exitCode"].(json.Number); ok {
		if code, err := exit.Int64(); err == nil && code != 0 {
			failed = true
		}
	}
	activity["failed"] = failed
	if target := codexFindActivityString(item, []string{"query", "queries"}, 0); target != "" {
		activity["display_target"] = compactCodexTarget(target)
	}
	if results, ok := item["results"].([]any); ok {
		updated := make(map[string]string, len(state.CodexCitations))
		for key, value := range state.CodexCitations {
			updated[key] = value
		}
		for _, value := range results {
			result, ok := value.(map[string]any)
			if !ok {
				continue
			}
			reference, found := firstPresentString(result, "ref_id", "refId")
			url, ok := result["url"].(string)
			if found && reference != "" && ok && url != "" {
				updated[reference] = url
			}
		}
		state.CodexCitations = updated
	}
	return activity, nil
}

func codexSearchTitle(item map[string]any) (string, map[string]any) {
	translate := func(key, title string, args map[string]string) (string, map[string]any) {
		value := map[string]any{"key": "activity." + key}
		if len(args) > 0 {
			value["args"] = args
		}
		return title, value
	}
	nonempty := func(value any) string { s, _ := value.(string); return strings.TrimSpace(s) }
	if command, ok := item["command"].(string); ok {
		return command, nil
	}
	if query := nonempty(item["query"]); query != "" {
		return translate("search_for", "Search for "+query, map[string]string{"query": query})
	}
	actionValue, exists := item["action"]
	if !exists {
		return translate("searched_web", "Searched the web", nil)
	}
	action, _ := actionValue.(map[string]any)
	kind, _ := action["type"].(string)
	switch kind {
	case "search":
		query := nonempty(action["query"])
		if query == "" {
			if queries, ok := action["queries"].([]any); ok {
				for _, value := range queries {
					if query = nonempty(value); query != "" {
						break
					}
				}
			}
		}
		if query != "" {
			return translate("search_for", "Search for "+query, map[string]string{"query": query})
		}
		return translate("searched_web", "Searched the web", nil)
	case "openPage":
		if url := nonempty(action["url"]); url != "" {
			return translate("open_url", "Open "+url, map[string]string{"url": url})
		}
		return translate("opened_web_page", "Opened a web page", nil)
	case "findInPage":
		pattern, url := nonempty(action["pattern"]), nonempty(action["url"])
		if pattern != "" && url != "" {
			return translate("find_in_url", "Find "+pattern+" in "+url, map[string]string{"pattern": pattern, "url": url})
		}
		if pattern != "" {
			return translate("find_on_page", "Find "+pattern+" on the page", map[string]string{"pattern": pattern})
		}
		if url != "" {
			return translate("search_within_url", "Search within "+url, map[string]string{"url": url})
		}
		return translate("searched_within_page", "Searched within a web page", nil)
	default:
		if results, ok := item["results"].([]any); ok && len(results) > 0 {
			count := fmt.Sprint(len(results))
			if len(results) == 1 {
				return translate("browsed_page", "Browsed "+count+" page", map[string]string{"count": count})
			}
			return translate("browsed_pages", "Browsed "+count+" pages", map[string]string{"count": count})
		}
		return translate("browsed_web", "Browsed the web", nil)
	}
}

func codexRewriteCitations(delta string, state *StableProjectionState) string {
	input := state.CodexCitationBuffer + delta
	state.CodexCitationBuffer = ""
	var output strings.Builder
	for {
		start := strings.Index(input, "\ue200")
		if start < 0 {
			output.WriteString(input)
			break
		}
		output.WriteString(input[:start])
		markerStart := start + len("\ue200")
		end := strings.Index(input[markerStart:], "\ue201")
		if end < 0 {
			state.CodexCitationBuffer = input[start:]
			break
		}
		markerEnd := markerStart + end
		parts := strings.Split(input[markerStart:markerEnd], "\ue202")
		var links []string
		if len(parts) > 0 && parts[0] == "cite" {
			for _, ref := range parts[1:] {
				url, ok := state.CodexCitations[ref]
				if !ok || ref == "" {
					continue
				}
				number, exists := state.CodexCitationNumbers[ref]
				if !exists {
					copy := make(map[string]uint64, len(state.CodexCitationNumbers)+1)
					for key, value := range state.CodexCitationNumbers {
						copy[key] = value
					}
					number = state.CodexCitationNext
					state.CodexCitationNext++
					copy[ref] = number
					state.CodexCitationNumbers = copy
				}
				url = strings.NewReplacer(`\`, `\\`, `(`, `\(`, `)`, `\)`).Replace(url)
				links = append(links, fmt.Sprintf("[%d](%s)", number, url))
			}
		}
		if len(links) > 0 {
			current := output.String()
			if current != "" {
				last, _ := utf8.DecodeLastRuneInString(current)
				if !unicode.IsSpace(last) {
					output.WriteByte(' ')
				}
			}
			output.WriteString(strings.Join(links, " "))
		}
		input = input[markerEnd+len("\ue201"):]
	}
	return output.String()
}
