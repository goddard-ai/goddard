package storage

import (
	"bytes"
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// DecodeStoredMessages converts valid persisted message rows to their wire
// representation. Invalid identities and roles omit the row; malformed
// optional metadata is discarded in the same way as the Rust store.
func DecodeStoredMessages(rows []StoredMessageColumns) []map[string]any {
	result := make([]map[string]any, 0, len(rows))
	for _, row := range rows {
		id, err := wireuuid.Normalize(row.ID)
		if err != nil || (row.Role != "user" && row.Role != "assistant" && row.Role != "system") {
			continue
		}
		message := map[string]any{"id": id, "turn_id": optionalID(row.TurnID), "role": row.Role, "content": row.Content, "created_at": uint64(row.CreatedAt), "streaming": row.Streaming != 0}
		if row.DisplayContent != nil {
			message["display_content"] = *row.DisplayContent
		}
		if id := optionalID(row.SentByTask); id != nil {
			message["sent_by_task"] = *id
		}
		if row.Hidden != 0 {
			message["hidden"] = true
		}
		if value, ok := decodeArray(row.Attachments, decodeAttachment); ok && len(value) > 0 {
			message["attachments"] = value
		}
		if value, ok := decodeArray(row.Atoms, decodeAtom); ok && len(value) > 0 {
			message["atoms"] = value
		}
		for key, input := range map[string]*string{"notice": row.Notice, "report_trigger": row.ReportTrigger, "reference_context": row.ReferenceContext} {
			if input == nil {
				continue
			}
			var value map[string]any
			var ok bool
			switch key {
			case "notice":
				value, ok = decodeNotice([]byte(*input))
			case "report_trigger":
				value, ok = decodeReportTrigger([]byte(*input))
			case "reference_context":
				value, ok = decodeReferenceContext([]byte(*input))
			}
			if ok {
				message[key] = value
			}
		}
		result = append(result, message)
	}
	return result
}

func optionalID(input *string) *string {
	if input == nil {
		return nil
	}
	id, err := wireuuid.Normalize(*input)
	if err != nil {
		return nil
	}
	return &id
}

type fieldSpec struct {
	name, kind string
	optional   bool
}

// decodeObject implements the exact field names and required/default behavior
// for the small serde structs nested in persisted messages.
func decodeObject(raw []byte, specs ...fieldSpec) (map[string]any, bool) {
	names := make([]string, len(specs))
	for i, spec := range specs {
		names[i] = spec.name
	}
	fields, err := strictFields(raw, names...)
	if err != nil {
		return nil, false
	}
	result := make(map[string]any)
	for _, spec := range specs {
		value, exists := fields[spec.name]
		if !exists || bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
			if spec.optional {
				continue
			}
			return nil, false
		}
		switch spec.kind {
		case "string", "id":
			var s string
			if json.Unmarshal(value, &s) != nil {
				return nil, false
			}
			if spec.kind == "id" {
				s, err = wireuuid.Normalize(s)
				if err != nil {
					return nil, false
				}
			}
			result[spec.name] = s
		case "bool":
			var b bool
			if json.Unmarshal(value, &b) != nil {
				return nil, false
			}
			result[spec.name] = b
		case "uint":
			var n uint64
			if json.Unmarshal(value, &n) != nil {
				return nil, false
			}
			result[spec.name] = n
		default:
			return nil, false
		}
	}
	return result, true
}

func decodeArray(raw string, decode func([]byte) (map[string]any, bool)) ([]map[string]any, bool) {
	var items []json.RawMessage
	if bytes.Equal(bytes.TrimSpace([]byte(raw)), []byte("null")) || json.Unmarshal([]byte(raw), &items) != nil {
		return nil, false
	}
	result := make([]map[string]any, 0, len(items))
	for _, item := range items {
		value, ok := decode(item)
		if !ok {
			return nil, false
		}
		result = append(result, value)
	}
	return result, true
}
func decodeAttachment(raw []byte) (map[string]any, bool) {
	return decodeObject(raw, fieldSpec{"path", "string", false}, fieldSpec{"mention", "string", false}, fieldSpec{"name", "string", false}, fieldSpec{"is_dir", "bool", false}, fieldSpec{"is_image", "bool", false}, fieldSpec{"blob_reference", "string", true}, fieldSpec{"pasted_text_preview", "string", true}, fieldSpec{"session_id", "id", true})
}
func decodeAtom(raw []byte) (map[string]any, bool) {
	return decodeObject(raw, fieldSpec{"label", "string", false}, fieldSpec{"payload", "string", false}, fieldSpec{"session_id", "id", true})
}
func decodeReferenceContext(raw []byte) (map[string]any, bool) {
	return decodeObject(raw, fieldSpec{"projectRoot", "string", false}, fieldSpec{"worktree", "string", true})
}
func decodeReportTrigger(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "eventId", "employee", "employeeName", "jobTitle", "kind", "boundary", "referenceContext")
	if err != nil {
		return nil, false
	}
	result, ok := decodeObject(filteredJSON(fields), fieldSpec{"eventId", "id", false}, fieldSpec{"employee", "id", false}, fieldSpec{"employeeName", "string", false}, fieldSpec{"jobTitle", "string", false}, fieldSpec{"kind", "string", false}, fieldSpec{"boundary", "string", false})
	if !ok {
		return nil, false
	}
	if !oneOf(result["kind"].(string), "finished", "failed", "blocker", "finishedWithBlocker", "interrupted", "planFinalized") || !oneOf(result["boundary"].(string), "opening", "steer") {
		return nil, false
	}
	if value, exists := fields["referenceContext"]; exists && !bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
		context, ok := decodeReferenceContext(value)
		if !ok {
			return nil, false
		}
		result["referenceContext"] = context
	}
	return result, true
}
func oneOf(value string, choices ...string) bool {
	for _, choice := range choices {
		if choice == value {
			return true
		}
	}
	return false
}

func decodeNotice(raw []byte) (map[string]any, bool) {
	// First find the tag, then enforce duplicate and field handling for that
	// variant; fields belonging to another variant are ignored by serde.
	tag, err := strictFields(raw, "type")
	if err != nil {
		return nil, false
	}
	var kind string
	if json.Unmarshal(tag["type"], &kind) != nil {
		return nil, false
	}
	specs := []fieldSpec{{"type", "string", false}}
	switch kind {
	case "bossAnswer":
		specs = append(specs, fieldSpec{"prompt", "id", false}, fieldSpec{"excerpt", "string", false})
	case "bossOutcomeCompleted":
		specs = append(specs, fieldSpec{"outcome", "id", false})
	case "bossNeedsHandoff":
		specs = append(specs, fieldSpec{"employee", "id", false}, fieldSpec{"project", "string", false}, fieldSpec{"outcome", "string", true})
	case "bossDecision":
		specs = append(specs, fieldSpec{"employee", "id", false}, fieldSpec{"blocker", "string", false})
	case "status":
		specs = append(specs, fieldSpec{"kind", "string", false})
	case "providerSwitched":
		specs = append(specs, fieldSpec{"from", "string", false}, fieldSpec{"to", "string", false}, fieldSpec{"restarted", "bool", true})
	case "landed":
		specs = append(specs, fieldSpec{"base", "string", false}, fieldSpec{"ahead", "uint", false})
	case "transferReceived":
		specs = append(specs, fieldSpec{"peerName", "string", false}, fieldSpec{"title", "string", false}, fieldSpec{"path", "string", false}, fieldSpec{"isDir", "bool", false}, fieldSpec{"isImage", "bool", false}, fieldSpec{"sizeBytes", "uint", false}, fieldSpec{"entryCount", "uint", true})
	default:
		return nil, false
	}
	names := make([]string, 0, len(specs)+1)
	for _, spec := range specs {
		names = append(names, spec.name)
	}
	if kind == "landed" {
		names = append(names, "commits")
	}
	if kind == "transferReceived" {
		names = append(names, "entries")
	}
	fields, err := strictFields(raw, names...)
	if err != nil {
		return nil, false
	}
	for _, key := range []string{"restarted", "entryCount"} {
		if value, exists := fields[key]; exists && bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
			return nil, false
		}
	}
	result, ok := decodeObject(filteredJSON(fields), specs...)
	if !ok {
		return nil, false
	}
	switch kind {
	case "bossNeedsHandoff":
		if _, exists := result["outcome"]; !exists {
			result["outcome"] = nil
		}
	case "status":
		if !oneOf(result["kind"].(string), "stopped", "completed", "stoppedBeforeResponse", "outOfContext", "declined", "stoppedWithReason", "exited", "interrupted", "startFailed", "error", "goal", "projectSwitched", "modelSwitched") {
			return nil, false
		}
	case "providerSwitched":
		for _, key := range []string{"from", "to"} {
			provider, ok := canonicalProvider(result[key].(string))
			if !ok {
				return nil, false
			}
			result[key] = provider
		}
		if value, exists := result["restarted"]; exists && !value.(bool) {
			delete(result, "restarted")
		}
	case "landed":
		value, exists := fields["commits"]
		if !exists {
			return nil, false
		}
		commits, ok := decodeArray(string(value), func(raw []byte) (map[string]any, bool) {
			return decodeObject(raw, fieldSpec{"sha", "string", false}, fieldSpec{"short_sha", "string", false}, fieldSpec{"subject", "string", false}, fieldSpec{"body", "string", false}, fieldSpec{"author", "string", false}, fieldSpec{"author_email", "string", false}, fieldSpec{"authored_at", "uint", false}, fieldSpec{"additions", "uint", false}, fieldSpec{"deletions", "uint", false})
		})
		if !ok {
			return nil, false
		}
		result["commits"] = commits
	case "transferReceived":
		if _, exists := result["entryCount"]; !exists {
			result["entryCount"] = uint64(0)
		}
		if value, exists := fields["entries"]; exists {
			entries, ok := decodeArray(string(value), func(raw []byte) (map[string]any, bool) {
				return decodeObject(raw, fieldSpec{"name", "string", false}, fieldSpec{"isDir", "bool", false}, fieldSpec{"sizeBytes", "uint", false})
			})
			if !ok {
				return nil, false
			}
			if len(entries) > 0 {
				result["entries"] = entries
			}
		}
	}
	return result, true
}
