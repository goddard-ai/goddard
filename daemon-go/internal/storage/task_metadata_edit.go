package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"reflect"
	"strings"
)

// TaskMetadataEdit is a decoded user-owned metadata change. Applying it does
// not validate daemon authorization, task lifecycle, revision or persistence.
type TaskMetadataEdit struct {
	kind   string
	values map[string]any
}

// Kind returns the wire variant of the decoded edit.
func (e TaskMetadataEdit) Kind() string { return e.kind }

// DecodeTaskMetadataEdit decodes all current Rust TaskMetadataEdit variants.
// Unknown fields are ignored, duplicate known fields and invalid values fail.
func DecodeTaskMetadataEdit(raw json.RawMessage) (TaskMetadataEdit, error) {
	invalid := func() (TaskMetadataEdit, error) { return TaskMetadataEdit{}, errors.New("invalid task metadata edit") }
	tag, err := strictFields(raw, "type")
	if err != nil {
		return invalid()
	}
	var kind string
	if len(tag["type"]) == 0 || json.Unmarshal(tag["type"], &kind) != nil {
		return invalid()
	}
	var names []string
	switch kind {
	case "rename":
		names = []string{"type", "title"}
	case "archive":
		names = []string{"type", "archived_at"}
	case "placement":
		names = []string{"type", "dormant_at", "dormant_exempt_until", "pinned_at"}
	case "workspace":
		names = []string{"type", "workspace", "moved_from"}
	case "configuration":
		names = []string{"type", "configuration", "auto_route", "route_decision"}
	default:
		return invalid()
	}
	fields, err := strictFields(raw, names...)
	if err != nil {
		return invalid()
	}
	values := map[string]any{}
	switch kind {
	case "rename":
		object, ok := decodeObject(filteredJSON(fields), fieldSpec{"title", "string", false})
		if !ok {
			return invalid()
		}
		values["title"] = object["title"]
	case "archive", "placement":
		keys := []string{"archived_at"}
		if kind == "placement" {
			keys = []string{"dormant_at", "dormant_exempt_until", "pinned_at"}
		}
		for _, key := range keys {
			value := fields[key]
			if len(value) == 0 || bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
				values[key] = nil
				continue
			}
			var n uint64
			if json.Unmarshal(value, &n) != nil {
				return invalid()
			}
			values[key] = n
		}
	case "workspace":
		workspace, ok := decodeWorkspace(fields["workspace"])
		if !ok {
			return invalid()
		}
		if workspace["kind"] == "worktree" {
			// The persisted-state migration backfills a missing name; a wire
			// edit uses serde's empty-string default without that migration.
			parts, err := strictFields(fields["workspace"], "name")
			if err != nil {
				return invalid()
			}
			name := ""
			if rawName, exists := parts["name"]; exists && json.Unmarshal(rawName, &name) != nil {
				return invalid()
			}
			workspace["name"] = name
		}
		values["workspace"] = workspace
		rawMoved := fields["moved_from"]
		if len(rawMoved) == 0 || bytes.Equal(bytes.TrimSpace(rawMoved), []byte("null")) {
			values["workspace_moved_from"] = nil
		} else {
			var v string
			if json.Unmarshal(rawMoved, &v) != nil {
				return invalid()
			}
			values["workspace_moved_from"] = v
		}
	case "configuration":
		config, ok := decodePromptConfiguration(fields["configuration"])
		if !ok {
			return invalid()
		}
		object, ok := decodeObject(filteredJSON(fields), fieldSpec{"auto_route", "bool", false})
		if !ok {
			return invalid()
		}
		values["provider"] = config["provider"]
		options := config["options"].(map[string]any)
		for input, output := range map[string]string{"mode": "runtime_mode", "model": "model", "reasoningEffort": "reasoning_effort", "serviceTier": "service_tier", "contextWindow": "context_window"} {
			values[output] = options[input]
		}
		values["auto_route"] = object["auto_route"]
		route := fields["route_decision"]
		if len(route) == 0 || bytes.Equal(bytes.TrimSpace(route), []byte("null")) {
			values["route_decision"] = nil
		} else {
			decoded, ok := decodeRouteDecision(route)
			if !ok {
				return invalid()
			}
			values["route_decision"] = decoded
		}
	}
	return TaskMetadataEdit{kind: kind, values: values}, nil
}

// ApplyTaskMetadataEdit copies the session and applies the decoded field edit.
// The caller performs command-level validation, revision/timestamp updates,
// archive cascades, and durable commit before publishing the result.
func ApplyTaskMetadataEdit(session map[string]json.RawMessage, edit TaskMetadataEdit) (map[string]json.RawMessage, error) {
	if edit.values == nil {
		return nil, errors.New("invalid task metadata edit")
	}
	result := cloneSession(session)
	for key, value := range edit.values {
		if edit.kind == "rename" && key == "title" {
			value = strings.TrimSpace(value.(string))
		}
		encoded, err := json.Marshal(value)
		if err != nil {
			return nil, err
		}
		result[key] = encoded
	}
	if edit.kind == "rename" {
		result["agent_rename_allowed"] = json.RawMessage("false")
	}
	return result, nil
}

// MatchesSidebar compares only the field owned by the edit. Placement and
// archive timestamps identify a state, not the time chosen by another client.
func (e TaskMetadataEdit) MatchesSidebar(row map[string]json.RawMessage) bool {
	// Rust does not treat workspace moves as idempotent field assignments.
	if e.kind == "workspace" {
		return false
	}
	for key, want := range e.values {
		switch key {
		case "archived_at", "dormant_at", "pinned_at":
			if metadataPresent(row, key) != (want != nil) {
				return false
			}
		case "title":
			if strings.TrimSpace(metadataString(row, key)) != strings.TrimSpace(want.(string)) {
				return false
			}
		case "auto_route":
			if metadataBool(row, key) != want {
				return false
			}
		default:
			raw := row[key]
			if len(raw) == 0 {
				raw = json.RawMessage("null")
			}
			if key == "route_decision" && string(raw) != "null" {
				current, ok := decodeRouteDecision(raw)
				if !ok || !reflect.DeepEqual(current, want) {
					return false
				}
				continue
			}
			expected, err := json.Marshal(want)
			if err != nil || !bytes.Equal(bytes.TrimSpace(raw), expected) {
				return false
			}
		}
	}
	return true
}
