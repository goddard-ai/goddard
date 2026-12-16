package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func savedObjects(session sessionFields, key string) ([]sessionFields, error) {
	raw := session[key]
	if len(raw) == 0 {
		return []sessionFields{}, nil
	}
	var rows []sessionFields
	if err := json.Unmarshal(raw, &rows); err != nil || rows == nil {
		return nil, errors.New("invalid session " + key)
	}
	for _, row := range rows {
		if row == nil {
			return nil, errors.New("invalid session " + key)
		}
	}
	return rows, nil
}

func savedID(fields sessionFields, key string) (string, error) {
	if !saveNonNull(fields[key]) {
		return "", nil
	}
	var id string
	if json.Unmarshal(fields[key], &id) != nil {
		return "", errors.New("invalid " + key)
	}
	return wireuuid.Normalize(id)
}

func savedArrayNonempty(fields sessionFields, key string) bool {
	var items []json.RawMessage
	return json.Unmarshal(fields[key], &items) == nil && len(items) > 0
}

// preserveTaskViewSave protects the daemon's complete provider projection
// while merging the client-authored presentation that task views can omit.
// Both sessions must be validated and existing must be hydrated by the caller.
func preserveTaskViewSave(existing, incoming sessionFields) (sessionFields, error) {
	result := cloneSession(incoming)
	oldWS, err := saveMetadataValue(existing, "workspace")
	if err != nil {
		return nil, err
	}
	newWS, err := saveMetadataValue(incoming, "workspace")
	if err != nil {
		return nil, err
	}
	if oldWS.(map[string]any)["kind"] == "worktree" && newWS.(map[string]any)["kind"] == "newWorktree" {
		copySaveField(result, existing, "workspace")
	}
	oldMessages, err := savedObjects(existing, "messages")
	if err != nil {
		return nil, err
	}
	newMessages, err := savedObjects(incoming, "messages")
	if err != nil {
		return nil, err
	}
	oldTurns, err := savedObjects(existing, "turns")
	if err != nil {
		return nil, err
	}
	newTurns, err := savedObjects(incoming, "turns")
	if err != nil {
		return nil, err
	}
	presentations := make(map[string]sessionFields, len(newMessages))
	for _, message := range newMessages {
		id, err := savedID(message, "id")
		if err != nil || id == "" {
			return nil, errors.New("invalid message identity")
		}
		presentations[id] = message
	}
	messages := make([]sessionFields, 0, len(oldMessages)+len(newMessages))
	for _, original := range oldMessages {
		message := cloneSession(original)
		id, err := savedID(message, "id")
		if err != nil || id == "" {
			return nil, errors.New("invalid message identity")
		}
		presentation := presentations[id]
		if presentation != nil {
			role := metadataString(message, "role")
			sameRole := metadataString(presentation, "role") == role
			if role == "system" && sameRole && !saveNonNull(message["turn_id"]) && !saveNonNull(message["notice"]) && !saveNonNull(presentation["turn_id"]) {
				var notice struct {
					Type string `json:"type"`
				}
				_ = json.Unmarshal(presentation["notice"], &notice)
				if notice.Type == "landed" {
					copySaveField(message, presentation, "content")
					copySaveField(message, presentation, "notice")
				}
			}
			if role == "user" && sameRole && metadataString(message, "content") == metadataString(presentation, "content") && (saveNonNull(presentation["display_content"]) || savedArrayNonempty(presentation, "attachments") || savedArrayNonempty(presentation, "atoms")) {
				copySaveField(message, presentation, "display_content")
				if savedArrayNonempty(presentation, "attachments") {
					copySaveField(message, presentation, "attachments")
				}
				copySaveField(message, presentation, "atoms")
			}
		}
		messages = append(messages, message)
	}
	turns := make([]sessionFields, 0, len(oldTurns)+1)
	failures := make(map[string]bool)
	turnIDs := make(map[string]bool)
	for _, original := range oldTurns {
		turn := cloneSession(original)
		id, err := savedID(turn, "id")
		if err != nil || id == "" {
			return nil, errors.New("invalid turn identity")
		}
		turnIDs[id] = true
		if metadataString(turn, "status") == "running" && !metadataBool(turn, "provider_turn_started") {
			for _, candidate := range newTurns {
				candidateID, err := savedID(candidate, "id")
				if err != nil {
					return nil, err
				}
				if candidateID == id && !metadataBool(candidate, "provider_turn_started") && metadataString(candidate, "status") != "running" {
					failures[id] = true
					for _, key := range []string{"status", "interruption", "completed_at"} {
						copySaveField(turn, candidate, key)
					}
					break
				}
			}
		}
		turns = append(turns, turn)
	}
	known := make(map[string]bool)
	for _, message := range messages {
		id, _ := savedID(message, "id")
		known[id] = true
	}
	// Rust evaluates this filter against the pre-extension message list.
	for _, message := range newMessages {
		id, err := savedID(message, "id")
		if err != nil {
			return nil, err
		}
		turn, err := savedID(message, "turn_id")
		if err != nil {
			return nil, err
		}
		if saveNonNull(message["notice"]) && failures[turn] && !known[id] {
			messages = append(messages, cloneSession(message))
		}
	}
	active := len(oldTurns) > 0 && metadataString(oldTurns[len(oldTurns)-1], "status") == "running"
	if !active && len(newTurns) > 0 {
		turn := newTurns[len(newTurns)-1]
		id, err := savedID(turn, "id")
		if err != nil {
			return nil, err
		}
		if id != "" && metadataString(turn, "status") == "running" && !metadataBool(turn, "provider_turn_started") && !turnIDs[id] {
			oldQueue, err := savedQueue(existing)
			if err != nil {
				return nil, err
			}
			for _, message := range newMessages {
				turnID, err := savedID(message, "turn_id")
				if err != nil {
					return nil, err
				}
				if turnID != id || metadataString(message, "role") != "user" {
					continue
				}
				messageID, err := savedID(message, "id")
				if err != nil {
					return nil, err
				}
				durable := false
				for _, queued := range oldQueue {
					if queued.durable && queued.id == messageID {
						durable = true
						break
					}
				}
				if !durable {
					turns = append(turns, cloneSession(turn))
					messages = append(messages, cloneSession(message))
				}
				break
			}
		}
	}
	known = make(map[string]bool)
	for _, message := range messages {
		id, _ := savedID(message, "id")
		known[id] = true
	}
	for _, message := range newMessages {
		id, err := savedID(message, "id")
		if err != nil {
			return nil, err
		}
		if metadataString(message, "role") == "system" && !known[id] {
			messages = append(messages, cloneSession(message))
		}
	}
	result["messages"], _ = json.Marshal(messages)
	result["turns"], _ = json.Marshal(turns)
	copySaveField(result, existing, "transcript_blocks")
	copySaveField(result, existing, "runtime_event_cursor")
	if metadataBool(existing, "antigravity_acp") || metadataBool(incoming, "antigravity_acp") {
		result["antigravity_acp"] = json.RawMessage("true")
	} else {
		delete(result, "antigravity_acp")
	}
	oldProvider, err := saveMetadataValue(existing, "provider")
	if err != nil {
		return nil, err
	}
	newProvider, err := saveMetadataValue(incoming, "provider")
	if err != nil {
		return nil, err
	}
	if oldProvider == newProvider {
		for _, key := range []string{"provider_cursor", "context_usage", "available_commands"} {
			copySaveField(result, existing, key)
		}
	}
	var goal sessionFields
	_ = json.Unmarshal(incoming["thread_goal"], &goal)
	if !saveNonNull(goal["managedId"]) {
		copySaveField(result, existing, "thread_goal")
	}
	if len(failures) == 0 {
		copySaveField(result, existing, "status")
	}
	copySaveField(result, existing, "last_reply_at")
	oldUpdated, err := saveUint(existing, "updated_at")
	if err != nil {
		return nil, err
	}
	newUpdated, err := saveUint(incoming, "updated_at")
	if err != nil {
		return nil, err
	}
	if oldUpdated > newUpdated {
		copySaveField(result, existing, "updated_at")
	}
	return result, nil
}
