package storage

import (
	"bytes"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

func decodeReasoning(raw []byte) (map[string]any, bool) {
	return decodeObject(raw, fieldSpec{"content", "string", false}, fieldSpec{"started_at_ms", "uint", false}, fieldSpec{"finished_at_ms", "uint", false})
}

func decodeActivity(raw []byte) (map[string]any, bool) {
	names := []string{"id", "source_id", "kind", "title", "title_i18n", "tool_name", "mcp_server", "detail", "arguments", "output", "output_truncated", "image_urls", "failed", "complete", "file_changes", "display_target", "display_description", "reasoning"}
	fields, err := strictFields(raw, names...)
	if err != nil {
		return nil, false
	}
	result, ok := decodeObject(filteredJSON(fields), fieldSpec{"id", "id", false}, fieldSpec{"source_id", "string", true}, fieldSpec{"kind", "string", false}, fieldSpec{"title", "string", false}, fieldSpec{"tool_name", "string", true}, fieldSpec{"mcp_server", "string", true}, fieldSpec{"detail", "string", true}, fieldSpec{"arguments", "string", true}, fieldSpec{"output", "string", true}, fieldSpec{"output_truncated", "bool", true}, fieldSpec{"failed", "bool", true}, fieldSpec{"complete", "bool", false}, fieldSpec{"display_target", "string", true}, fieldSpec{"display_description", "string", true})
	if !ok || !oneOf(result["kind"].(string), "reasoning", "command", "fileChange", "fileRead", "fileSearch", "fileList", "search", "plan", "tool", "projectMap") {
		return nil, false
	}
	for _, key := range []string{"output_truncated", "failed"} {
		if raw, exists := fields[key]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, false
		}
	}
	if _, exists := result["source_id"]; !exists {
		result["source_id"] = nil
	}
	if _, exists := result["detail"]; !exists {
		result["detail"] = nil
	}
	if _, exists := result["failed"]; !exists {
		result["failed"] = false
	}
	if value, exists := result["output_truncated"]; exists && !value.(bool) {
		delete(result, "output_truncated")
	}
	if raw, exists := fields["image_urls"]; exists {
		var items []json.RawMessage
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &items) != nil {
			return nil, false
		}
		values := make([]string, 0, len(items))
		for _, item := range items {
			var value string
			if bytes.Equal(bytes.TrimSpace(item), []byte("null")) || !wirejson.ValidSurrogates(item) || json.Unmarshal(item, &value) != nil {
				return nil, false
			}
			values = append(values, value)
		}
		if len(values) > 0 {
			result["image_urls"] = values
		}
	}
	if raw, exists := fields["file_changes"]; exists {
		changes, ok := decodeArray(string(raw), func(raw []byte) (map[string]any, bool) {
			value, ok := decodeObject(raw, fieldSpec{"path", "string", false}, fieldSpec{"additions", "uint", true}, fieldSpec{"deletions", "uint", true}, fieldSpec{"status", "string", true}, fieldSpec{"diff", "string", true})
			if !ok {
				return nil, false
			}
			if status, exists := value["status"]; exists && !oneOf(status.(string), "added", "modified", "deleted") {
				return nil, false
			}
			return value, true
		})
		if !ok {
			return nil, false
		}
		if len(changes) > 0 {
			result["file_changes"] = changes
		}
	}
	if raw, exists := fields["reasoning"]; exists && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		value, ok := decodeReasoning(raw)
		if !ok {
			return nil, false
		}
		result["reasoning"] = value
	}
	if raw, exists := fields["title_i18n"]; exists && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		label, ok := decodeTranslation(raw)
		if !ok {
			return nil, false
		}
		result["title_i18n"] = label
	}
	return result, true
}

func decodeTranslation(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "key", "args")
	if err != nil {
		return nil, false
	}
	value, ok := decodeObject(filteredJSON(fields), fieldSpec{"key", "string", false})
	if !ok {
		return nil, false
	}
	if raw, exists := fields["args"]; exists {
		var args map[string]json.RawMessage
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || !wirejson.ValidSurrogates(raw) || json.Unmarshal(raw, &args) != nil || args == nil {
			return nil, false
		}
		out := make(map[string]string, len(args))
		for key, item := range args {
			var s string
			if bytes.Equal(bytes.TrimSpace(item), []byte("null")) || json.Unmarshal(item, &s) != nil {
				return nil, false
			}
			out[key] = s
		}
		if len(out) > 0 {
			value["args"] = out
		}
	}
	return value, true
}

func decodeTranscriptBlock(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "after_message", "turn_id", "content")
	if err != nil {
		return nil, false
	}
	block, ok := decodeObject(filteredJSON(fields), fieldSpec{"after_message", "uint", false}, fieldSpec{"turn_id", "id", true})
	if !ok {
		return nil, false
	}
	if _, exists := block["turn_id"]; !exists {
		block["turn_id"] = nil
	}
	content, err := strictFields(fields["content"], "kind", "data")
	if err != nil {
		return nil, false
	}
	var kind string
	if json.Unmarshal(content["kind"], &kind) != nil {
		return nil, false
	}
	var activities []map[string]any
	switch kind {
	case "activities":
		activities, ok = decodeArray(string(content["data"]), decodeActivity)
		if !ok {
			return nil, false
		}
	case "reasoning":
		reasoning, ok := decodeReasoning(content["data"])
		if !ok {
			return nil, false
		}
		var id [16]byte
		if _, err := rand.Read(id[:]); err != nil {
			return nil, false
		}
		id[6] = id[6]&0x0f | 0x40
		id[8] = id[8]&0x3f | 0x80
		hexID := hex.EncodeToString(id[:])
		uuid := hexID[:8] + "-" + hexID[8:12] + "-" + hexID[12:16] + "-" + hexID[16:20] + "-" + hexID[20:]
		activities = []map[string]any{{"id": uuid, "source_id": nil, "kind": "reasoning", "title": "Reasoning", "detail": nil, "failed": false, "complete": true, "reasoning": reasoning}}
	default:
		return nil, false
	}
	block["content"] = map[string]any{"kind": "activities", "data": activities}
	return block, true
}

func normalizeTranscriptBlocks(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	if raw, exists := detail["transcript_blocks"]; exists {
		blocks, ok := decodeArray(string(raw), decodeTranscriptBlock)
		if !ok {
			return nil, errors.New("invalid transcript blocks")
		}
		result["transcript_blocks"], _ = json.Marshal(blocks)
	} else {
		result["transcript_blocks"] = json.RawMessage("[]")
	}
	return result, nil
}
