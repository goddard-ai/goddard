package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var errIncompleteToolText = errors.New("stored tool text is incomplete")

// RestoreDetailText checks the history lineage and restores external tool text
// into a copy of the detail JSON. It does not decode or validate the complete
// AgentSession and must not be used as a hydrated session by itself.
func RestoreDetailText(rows *StoredDetailRows) (json.RawMessage, error) {
	known, err := strictFields([]byte(rows.Data), "history_generation", "transcript_blocks")
	if err != nil {
		return nil, err
	}
	var generation uint64
	if value, exists := known["history_generation"]; exists {
		if bytes.Equal(bytes.TrimSpace(value), []byte("null")) || json.Unmarshal(value, &generation) != nil {
			return nil, errors.New("invalid task history generation")
		}
	}
	if generation != rows.HistoryGeneration {
		return nil, errors.New("task history header and detail generations disagree")
	}
	if rows.ToolTextFields == 0 {
		return json.RawMessage(rows.Data), nil
	}
	if uint64(len(rows.ToolText)) != rows.ToolTextFields {
		return nil, errIncompleteToolText
	}
	var document map[string]json.RawMessage
	if err := json.Unmarshal([]byte(rows.Data), &document); err != nil {
		return nil, err
	}
	var blocks []json.RawMessage
	if raw, ok := known["transcript_blocks"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &blocks) != nil {
			return nil, errors.New("invalid transcript blocks")
		}
	}
	type activityLocation struct{ block, index int }
	locations := make(map[string]activityLocation)
	blockFields := make([]map[string]json.RawMessage, len(blocks))
	contents := make([]map[string]json.RawMessage, len(blocks))
	activities := make([][]map[string]json.RawMessage, len(blocks))
	for i, raw := range blocks {
		fields, err := strictFields(raw, "after_message", "turn_id", "content")
		if err != nil {
			return nil, err
		}
		if json.Unmarshal(raw, &blockFields[i]) != nil {
			return nil, errors.New("invalid transcript block")
		}
		content, err := strictFields(fields["content"], "kind", "data")
		if err != nil {
			return nil, err
		}
		if json.Unmarshal(fields["content"], &contents[i]) != nil {
			return nil, errors.New("invalid transcript block content")
		}
		var kind string
		if json.Unmarshal(content["kind"], &kind) != nil {
			return nil, errors.New("invalid transcript block kind")
		}
		if kind == "reasoning" {
			continue
		}
		if kind != "activities" {
			return nil, errors.New("invalid transcript block kind")
		}
		var items []json.RawMessage
		if bytes.Equal(bytes.TrimSpace(content["data"]), []byte("null")) || json.Unmarshal(content["data"], &items) != nil {
			return nil, errors.New("invalid transcript activities")
		}
		activities[i] = make([]map[string]json.RawMessage, len(items))
		for j, item := range items {
			fields, err := strictFields(item, "id", "detail", "arguments", "output")
			if err != nil {
				return nil, err
			}
			var id string
			if json.Unmarshal(fields["id"], &id) != nil {
				return nil, errors.New("invalid activity ID")
			}
			id, err = wireuuid.Normalize(id)
			if err != nil {
				return nil, err
			}
			if json.Unmarshal(item, &activities[i][j]) != nil {
				return nil, errors.New("invalid activity")
			}
			for _, field := range []string{"detail", "arguments", "output"} {
				if raw, ok := fields[field]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
					var value string
					if json.Unmarshal(raw, &value) != nil {
						return nil, errors.New("invalid activity text")
					}
				}
			}
			locations[id] = activityLocation{i, j}
		}
	}
	for _, text := range rows.ToolText {
		id, err := wireuuid.Normalize(text.EntryID)
		if err != nil {
			return nil, err
		}
		location, ok := locations[id]
		if !ok || (text.Field != "detail" && text.Field != "arguments" && text.Field != "output") || !utf8.ValidString(text.Content) {
			return nil, errIncompleteToolText
		}
		activity := activities[location.block][location.index]
		if raw, ok := activity[text.Field]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, errIncompleteToolText
		}
		activity[text.Field], _ = json.Marshal(text.Content)
	}
	for i := range blocks {
		if activities[i] == nil {
			continue
		}
		contents[i]["data"], err = json.Marshal(activities[i])
		if err != nil {
			return nil, err
		}
		blockFields[i]["content"], err = json.Marshal(contents[i])
		if err != nil {
			return nil, err
		}
		blocks[i], err = json.Marshal(blockFields[i])
		if err != nil {
			return nil, err
		}
	}
	document["transcript_blocks"], err = json.Marshal(blocks)
	if err != nil {
		return nil, err
	}
	encoded, err := json.Marshal(document)
	if err != nil {
		return nil, fmt.Errorf("encode restored detail: %w", err)
	}
	return encoded, nil
}
