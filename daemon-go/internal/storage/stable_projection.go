package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ProjectStableTextPage applies the currently ported plain-text runtime events
// to a detached hydrated session. Unsupported event kinds and native object
// deltas fail so their page cannot be acknowledged as applied. Callers must
// retain the returned columns and session for publication only after commit.
// nowSeconds, nowMillis and newMessageID supply the daemon's clock and UUID.
func ProjectStableTextPage(columns SessionColumns, session map[string]json.RawMessage, events []json.RawMessage, nowSeconds, nowMillis uint64, newMessageID func() (string, error)) (SessionColumns, map[string]json.RawMessage, error) {
	candidate := cloneSession(session)
	columns = cloneColumns(columns)
	if !sessionDetailLoaded(candidate) || newMessageID == nil {
		return columns, nil, errors.New("stable projection requires a loaded session and message identity source")
	}
	var turns, messages, blocks []map[string]json.RawMessage
	if err := json.Unmarshal(candidate["turns"], &turns); err != nil {
		return columns, nil, err
	}
	if err := json.Unmarshal(candidate["messages"], &messages); err != nil {
		return columns, nil, err
	}
	if raw := candidate["transcript_blocks"]; len(raw) > 0 {
		if err := json.Unmarshal(raw, &blocks); err != nil {
			return columns, nil, err
		}
	}
	var turnID string
	stopped := false
	if len(turns) > 0 {
		last := turns[len(turns)-1]
		status := jsonString(last["status"])
		if status == "running" {
			turnID = jsonString(last["id"])
		}
		stopped = status == "interrupted" && jsonString(last["interruption"]) == "you"
	}
	for _, raw := range events {
		fields, err := strictFields(raw, "event")
		if err != nil {
			return columns, nil, err
		}
		body, err := strictFields(fields["event"], "kind", "delta")
		if err != nil {
			return columns, nil, err
		}
		switch jsonString(body["kind"]) {
		case "sessionLive":
			continue
		case "turnDelta":
			if stopped {
				continue
			}
			if turnID == "" {
				return columns, nil, errors.New("stable text projection requires an active turn")
			}
			var delta string
			if len(body["delta"]) == 0 || bytes.Equal(bytes.TrimSpace(body["delta"]), []byte("null")) || json.Unmarshal(body["delta"], &delta) != nil {
				return columns, nil, errors.New("native runtime delta is not yet supported")
			}
			boundary := false
			if len(blocks) > 0 {
				block := blocks[len(blocks)-1]
				var activities []map[string]json.RawMessage
				if raw := block["activities"]; len(raw) > 0 {
					if err := json.Unmarshal(raw, &activities); err != nil {
						return columns, nil, err
					}
				}
				if len(activities) > 0 {
					item := activities[len(activities)-1]
					var complete bool
					_ = json.Unmarshal(item["complete"], &complete)
					if reasoning := bytes.TrimSpace(item["reasoning"]); len(reasoning) > 0 && !bytes.Equal(reasoning, []byte("null")) && !complete {
						var detail map[string]json.RawMessage
						if err := json.Unmarshal(reasoning, &detail); err != nil || detail == nil {
							return columns, nil, errors.New("invalid reasoning block")
						}
						detail["finished_at_ms"], _ = json.Marshal(nowMillis)
						item["reasoning"], _ = json.Marshal(detail)
						item["complete"] = json.RawMessage("true")
						block["activities"], _ = json.Marshal(activities)
					}
				}
				var after uint64
				_ = json.Unmarshal(block["after_message"], &after)
				boundary = jsonString(block["turn_id"]) == turnID && after == uint64(len(messages))
			}
			joined := false
			if len(messages) > 0 {
				last := messages[len(messages)-1]
				content := jsonString(last["content"])
				if jsonString(last["role"]) == "assistant" && jsonString(last["turn_id"]) == turnID && (!boundary || stableTextRejoins(content, delta)) {
					last["content"], _ = json.Marshal(content + delta)
					last["streaming"] = json.RawMessage("true")
					joined = true
				}
			}
			if !joined {
				id, err := newMessageID()
				if err != nil {
					return columns, nil, err
				}
				id, err = wireuuid.Normalize(id)
				if err != nil {
					return columns, nil, err
				}
				for _, message := range messages {
					if jsonString(message["id"]) == id {
						return columns, nil, errors.New("duplicate projected message identity")
					}
				}
				message := map[string]any{"id": id, "role": "assistant", "content": delta, "created_at": nowSeconds, "streaming": true, "turn_id": turnID}
				encoded, _ := json.Marshal(message)
				var item map[string]json.RawMessage
				_ = json.Unmarshal(encoded, &item)
				messages = append(messages, item)
			}
			columns.UpdatedAt = nowSeconds
			candidate["updated_at"], _ = json.Marshal(nowSeconds)
		default:
			return columns, nil, errors.New("unsupported stable runtime event")
		}
	}
	candidate["messages"], _ = json.Marshal(messages)
	if blocks != nil {
		candidate["transcript_blocks"], _ = json.Marshal(blocks)
	}
	return columns, candidate, nil
}

func jsonString(raw json.RawMessage) string {
	var value string
	_ = json.Unmarshal(raw, &value)
	return value
}
func stableTextRejoins(previous, delta string) bool {
	previous = strings.TrimRightFunc(previous, unicode.IsSpace)
	if previous == "" {
		return false
	}
	last, _ := utf8.DecodeLastRuneInString(previous)
	if strings.ContainsRune(".!?:…", last) {
		return false
	}
	first, _ := utf8.DecodeRuneInString(delta)
	return delta == "" || !unicode.IsUpper(first)
}
