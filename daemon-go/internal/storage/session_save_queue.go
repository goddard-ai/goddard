package storage

import (
	"encoding/json"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// preserveDaemonQueueFull prevents a full transcript projection from sending a
// durable queued prompt or restoring client copies of daemon-owned queue items.
// The caller must validate both sessions and apply the other full-save guards.
func preserveDaemonQueueFull(existing, incoming sessionFields) (sessionFields, error) {
	oldQueue, err := savedQueue(existing)
	if err != nil {
		return nil, err
	}
	newQueue, err := savedQueue(incoming)
	if err != nil {
		return nil, err
	}
	result := cloneSession(incoming)
	durable := make(map[string]bool)
	for _, item := range oldQueue {
		if item.durable {
			durable[item.id] = true
		}
	}
	if len(durable) > 0 {
		var messages []json.RawMessage
		if raw := result["messages"]; len(raw) > 0 {
			if err := json.Unmarshal(raw, &messages); err != nil || messages == nil {
				return nil, errors.New("invalid messages")
			}
		}
		type messageItem struct {
			raw        json.RawMessage
			id, turnID string
		}
		items := make([]messageItem, 0, len(messages))
		var unwindID string
		for _, raw := range messages {
			var fields struct {
				ID     string  `json:"id"`
				TurnID *string `json:"turn_id"`
			}
			if err := json.Unmarshal(raw, &fields); err != nil {
				return nil, err
			}
			id, err := wireuuid.Normalize(fields.ID)
			if err != nil {
				return nil, err
			}
			turnID := ""
			if fields.TurnID != nil {
				turnID, err = wireuuid.Normalize(*fields.TurnID)
				if err != nil {
					return nil, err
				}
			}
			if unwindID == "" && durable[id] && turnID != "" {
				unwindID = turnID
			}
			items = append(items, messageItem{raw: raw, id: id, turnID: turnID})
		}
		unwound := false
		if unwindID != "" {
			copySaveField(result, existing, "status")
			var turns []json.RawMessage
			if raw := result["turns"]; len(raw) > 0 {
				if err := json.Unmarshal(raw, &turns); err != nil || turns == nil {
					return nil, errors.New("invalid turns")
				}
			}
			if len(turns) > 0 {
				last, ok := decodeSessionTurn(turns[len(turns)-1])
				if !ok {
					return nil, errors.New("invalid turn")
				}
				started, _ := last["provider_turn_started"].(bool)
				status := last["status"].(string)
				if last["id"].(string) == unwindID && !started && (status == "running" || status == "failed" || status == "interrupted") {
					turns = turns[:len(turns)-1]
					result["turns"], _ = json.Marshal(turns)
					unwound = true
				}
			}
		}
		kept := make([]json.RawMessage, 0, len(items))
		afterUnwind := 0
		for _, item := range items {
			if !(unwound && item.turnID == unwindID) {
				afterUnwind++
			}
			if !durable[item.id] && !(unwound && item.turnID == unwindID) {
				kept = append(kept, item.raw)
			}
		}
		if unwound && afterUnwind == 0 {
			delete(result, "auto_title")
			delete(result, "auto_title_is_prompt")
		}
		result["messages"], _ = json.Marshal(kept)
	}
	queue := make([]savedQueueItem, 0, len(oldQueue)+len(newQueue))
	for _, item := range newQueue {
		if !item.owned {
			queue = append(queue, item)
		}
	}
	for _, item := range oldQueue {
		if item.owned {
			queue = append(queue, item)
		}
	}
	sort.SliceStable(queue, func(i, j int) bool { return queue[i].createdAt < queue[j].createdAt })
	if len(queue) == 0 {
		delete(result, "queued_messages")
	} else {
		rows := make([]json.RawMessage, len(queue))
		for i := range queue {
			rows[i] = queue[i].raw
		}
		result["queued_messages"], _ = json.Marshal(rows)
	}
	return result, nil
}
