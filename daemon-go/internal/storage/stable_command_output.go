package storage

import (
	"bytes"
	"encoding/json"
	"strings"
)

// normalizeStableCommandOutput mirrors the Rust activity normalizer; the
// process stream itself keeps the provider's original bytes.
func normalizeStableCommandOutput(output string) string {
	output = strings.TrimSpace(output)
	if output == "" {
		return ""
	}
	var value any
	decoder := json.NewDecoder(strings.NewReader(output))
	decoder.UseNumber()
	if decoder.Decode(&value) != nil || !json.Valid([]byte(output)) || !stableCommandEnvelope(value) {
		return output
	}
	return stableCommandEnvelopeText(value, 0)
}

func stableCommandEnvelope(value any) bool {
	object, ok := value.(map[string]any)
	if !ok {
		return false
	}
	for _, key := range []string{"aggregatedOutput", "structuredContent", "stdout", "stderr", "toolCallId", "tool_call_id"} {
		if _, ok := object[key]; ok {
			return true
		}
	}
	_, hasContent := object["content"]
	_, hasResult := object["result"]
	_, hasOutput := object["output"]
	_, hasError := object["isError"]
	_, hasErrorSnake := object["is_error"]
	if (hasContent || hasResult || hasOutput) && (hasError || hasErrorSnake) {
		return true
	}
	if kind, ok := object["type"].(string); ok {
		var normalized strings.Builder
		for _, r := range kind {
			if r >= 'A' && r <= 'Z' {
				normalized.WriteRune(r + ('a' - 'A'))
			} else if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
				normalized.WriteRune(r)
			}
		}
		if oneOf(normalized.String(), "toolresult", "tooloutput", "commandresult", "commandoutput", "result", "text") {
			return true
		}
	}
	if content, ok := object["content"].([]any); ok && len(content) > 0 {
		for _, value := range content {
			child, ok := value.(map[string]any)
			if !ok {
				return false
			}
			if _, ok := child["type"].(string); !ok {
				return false
			}
		}
		return true
	}
	return false
}

func stableCommandEnvelopeText(value any, depth int) string {
	if depth > 6 {
		return ""
	}
	switch v := value.(type) {
	case string:
		v = strings.TrimSpace(v)
		if v == "" {
			return ""
		}
		var nested any
		decoder := json.NewDecoder(strings.NewReader(v))
		decoder.UseNumber()
		if decoder.Decode(&nested) == nil && json.Valid([]byte(v)) && stableCommandEnvelope(nested) {
			return stableCommandEnvelopeText(nested, depth+1)
		}
		return v
	case []any:
		var parts []string
		for _, child := range v {
			if !stableCommandOutputImage(child) {
				if text := stableCommandContentText(child, depth+1); text != "" {
					parts = append(parts, text)
				}
			}
		}
		return strings.TrimSpace(strings.Join(parts, "\n\n"))
	case map[string]any:
		if kind, _ := v["type"].(string); kind == "text" {
			if text, ok := v["text"].(string); ok {
				return strings.TrimSpace(text)
			}
			return ""
		}
		if structured, ok := v["structuredContent"]; ok && structured != nil {
			return stablePrettyJSON(structured)
		}
		if text, ok := v["aggregatedOutput"].(string); ok && strings.TrimSpace(text) != "" {
			return strings.TrimSpace(text)
		}
		var streams []string
		for _, key := range []string{"stdout", "stderr"} {
			if text, ok := v[key].(string); ok && strings.TrimSpace(text) != "" {
				streams = append(streams, strings.TrimSpace(text))
			}
		}
		if len(streams) > 0 {
			return strings.Join(streams, "\n")
		}
		for _, key := range []string{"content", "result", "output", "message", "text"} {
			if child, ok := v[key]; ok && child != nil {
				if text := stableCommandContentText(child, depth+1); text != "" {
					return text
				}
			}
		}
		return ""
	case nil:
		return ""
	default:
		return stableCompactJSON(v)
	}
}

func stableCommandContentText(value any, depth int) string {
	if stableCommandEnvelope(value) {
		return stableCommandEnvelopeText(value, depth)
	}
	switch value.(type) {
	case string, []any:
		return stableCommandEnvelopeText(value, depth)
	}
	if stableCommandOutputImage(value) {
		return ""
	}
	return stablePrettyJSON(value)
}
func stableCommandOutputImage(value any) bool {
	obj, ok := value.(map[string]any)
	if !ok {
		return false
	}
	kind, _ := obj["type"].(string)
	mime, _ := firstPresentString(obj, "mime", "mimeType", "mime_type")
	return kind == "image" || kind == "inputImage" || (kind == "file" && strings.HasPrefix(mime, "image/"))
}
func stablePrettyJSON(value any) string {
	var b bytes.Buffer
	encoder := json.NewEncoder(&b)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", "  ")
	if encoder.Encode(value) != nil {
		return ""
	}
	return strings.TrimSpace(b.String())
}
func stableCompactJSON(value any) string {
	var b bytes.Buffer
	encoder := json.NewEncoder(&b)
	encoder.SetEscapeHTML(false)
	if encoder.Encode(value) != nil {
		return ""
	}
	return strings.TrimSpace(b.String())
}
