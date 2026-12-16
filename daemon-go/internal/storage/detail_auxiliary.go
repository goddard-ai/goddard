package storage

import (
	"bytes"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

func decodeThreadGoal(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "objective", "status", "managedSinceMessage", "managedId", "managedLastTurn", "tokenBudget", "tokensUsed", "timeUsedSeconds")
	if err != nil {
		return nil, false
	}
	value, ok := decodeObject(filteredJSON(fields), fieldSpec{"objective", "string", false}, fieldSpec{"status", "string", false}, fieldSpec{"managedSinceMessage", "uint", true}, fieldSpec{"managedId", "id", true}, fieldSpec{"managedLastTurn", "id", true})
	if !ok || !oneOf(value["status"].(string), "active", "paused", "blocked", "usageLimited", "budgetLimited", "complete") {
		return nil, false
	}
	for _, key := range []string{"tokenBudget", "tokensUsed", "timeUsedSeconds"} {
		raw, exists := fields[key]
		if !exists {
			if key != "tokenBudget" {
				value[key] = int64(0)
			}
			continue
		}
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			if key == "tokenBudget" {
				continue
			}
			return nil, false
		}
		var n int64
		if json.Unmarshal(raw, &n) != nil {
			return nil, false
		}
		value[key] = n
	}
	return value, true
}

func decodeReportedCommand(raw []byte) (map[string]any, bool) {
	var name string
	if !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) && wirejson.ValidSurrogates(raw) && json.Unmarshal(raw, &name) == nil {
		return map[string]any{"name": name}, true
	}
	fields, err := strictFields(raw, "name", "description")
	if err != nil {
		return nil, false
	}
	value, ok := decodeObject(filteredJSON(fields), fieldSpec{"name", "string", false}, fieldSpec{"description", "string", true})
	if !ok {
		return nil, false
	}
	if raw, exists := fields["description"]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, false
	}
	if description, exists := value["description"]; exists && description.(string) == "" {
		delete(value, "description")
	}
	return value, true
}

func normalizeDetailAuxiliary(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	for _, key := range []string{"workspace_move", "pending_model_switch", "work_activity", "route_decision", "thread_goal"} {
		raw, exists := detail[key]
		if !exists {
			continue
		}
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			delete(result, key)
			continue
		}
		var value any
		switch key {
		case "workspace_move":
			fields, err := strictFields(raw, "from", "to", "projectSwitch", "crossRepo")
			if err != nil {
				return nil, errors.New("invalid " + key)
			}
			move, ok := decodeObject(filteredJSON(fields), fieldSpec{"from", "string", false}, fieldSpec{"to", "string", false}, fieldSpec{"projectSwitch", "bool", true}, fieldSpec{"crossRepo", "bool", true})
			if !ok {
				return nil, errors.New("invalid " + key)
			}
			for _, field := range []string{"projectSwitch", "crossRepo"} {
				if value, exists := fields[field]; exists && bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
					return nil, errors.New("invalid " + key)
				}
				if b, exists := move[field]; exists && !b.(bool) {
					delete(move, field)
				}
			}
			value = move
		case "pending_model_switch":
			decoded, ok := decodeObject(raw, fieldSpec{"from", "string", false}, fieldSpec{"to", "string", false})
			if !ok {
				return nil, errors.New("invalid " + key)
			}
			value = decoded
		case "work_activity":
			decoded := decodeWorkActivity(string(raw))
			if decoded == nil {
				return nil, errors.New("invalid " + key)
			}
			value = decoded
		case "route_decision":
			decoded, ok := decodeRouteDecision(raw)
			if !ok {
				return nil, errors.New("invalid " + key)
			}
			value = decoded
		case "thread_goal":
			decoded, ok := decodeThreadGoal(raw)
			if !ok {
				return nil, errors.New("invalid " + key)
			}
			value = decoded
		}
		result[key], _ = json.Marshal(value)
	}
	if raw, exists := detail["available_commands"]; exists {
		commands, ok := decodeArray(string(raw), decodeReportedCommand)
		if !ok {
			return nil, errors.New("invalid available_commands")
		}
		if len(commands) == 0 {
			delete(result, "available_commands")
		} else {
			result["available_commands"], _ = json.Marshal(commands)
		}
	}
	return result, nil
}
