package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"regexp"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableInputAnswer is the client answer shape used by the existing daemon.
type StableInputAnswer struct {
	QuestionID string   `json:"questionId"`
	Answers    []string `json:"answers"`
}

// StableApprovalResolution creates the native response for a provider's
// original option identity. It does not execute or retry a provider command.
func StableApprovalResolution(provider, optionID string) (json.RawMessage, error) {
	var value any
	switch {
	case provider == "codex":
		value = map[string]any{"decision": optionID}
	case stableACPProvider(provider):
		value = map[string]any{"optionId": optionID}
	default:
		return nil, errors.New("unsupported stable approval provider")
	}
	return json.Marshal(value)
}

var stableFloat = regexp.MustCompile(`^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$`)

// StableInputResolution applies the Rust daemon's schema-based conversion.
// Invalid boolean or numeric values remain strings, and unanswered fields are
// omitted. Duplicate question IDs retain the last provided answer.
func StableInputResolution(provider string, schema json.RawMessage, answers []StableInputAnswer) (json.RawMessage, error) {
	switch {
	case provider == "codex":
		values := map[string]any{}
		for _, answer := range answers {
			values[answer.QuestionID] = map[string]any{"answers": append([]string{}, answer.Answers...)}
		}
		return json.Marshal(map[string]any{"answers": values})
	case oneOf(provider, "cursor", "grok", "claude", "copilot", "deepSeek", "openCode", "muse") && bytes.HasPrefix(bytes.TrimSpace(schema), []byte("[")):
		if provider == "grok" {
			return grokQuestionResponse(schema, answers)
		}
		return cursorQuestionResponse(schema, answers)
	case stableACPProvider(provider):
		var schemaObject struct {
			Properties map[string]struct {
				Type string `json:"type"`
			} `json:"properties"`
		}
		if len(schema) > 0 {
			_ = json.Unmarshal(schema, &schemaObject)
		}
		content := map[string]any{}
		for _, answer := range answers {
			if len(answer.Answers) == 0 {
				continue
			}
			text := answer.Answers[0]
			var value any = text
			switch schemaObject.Properties[answer.QuestionID].Type {
			case "boolean":
				if text == "true" {
					value = true
				} else if text == "false" {
					value = false
				}
			case "integer":
				if parsed, err := strconv.ParseInt(text, 10, 64); err == nil {
					value = parsed
				}
			case "number":
				special := strings.ToLower(text)
				if strings.HasPrefix(special, "+") || strings.HasPrefix(special, "-") {
					special = special[1:]
				}
				if special == "nan" || special == "inf" || special == "infinity" {
					value = nil
				} else if stableFloat.MatchString(text) {
					parsed, err := strconv.ParseFloat(text, 64)
					if err == nil || errors.Is(err, strconv.ErrRange) {
						if math.IsInf(parsed, 0) || math.IsNaN(parsed) {
							value = nil
						} else {
							value = parsed
						}
					}
				}
			}
			content[answer.QuestionID] = value
		}
		return json.Marshal(map[string]any{"action": "accept", "content": content})
	default:
		return nil, errors.New("unsupported stable input provider")
	}
}

// StableCancelInputResolution returns the ACP cancellation response.
func StableCancelInputResolution(provider string) (json.RawMessage, error) {
	if !stableACPProvider(provider) {
		return nil, errors.New("unsupported stable input cancellation")
	}
	return json.RawMessage(`{"action":"cancel"}`), nil
}

// StableResolveEnvelope creates a canonical ResolveRequest command using the
// caller's durable command identity and the host-issued retry window. The
// caller must retain the exact envelope on ambiguous transport failure and
// reconcile host receipts before allowing a second decision for this request.
func StableResolveEnvelope(row StableLink, epoch uint64, retryWindowID, commandID, requestID string, resolution json.RawMessage) (runtimeipc.ActionEnvelope, error) {
	var empty runtimeipc.ActionEnvelope
	row, err := row.normalized()
	if err != nil {
		return empty, err
	}
	if row.Status != "live" {
		return empty, errors.New("stable runtime link is not live")
	}
	retryWindowID, err = wireuuid.Normalize(retryWindowID)
	if err != nil {
		return empty, err
	}
	commandID, err = wireuuid.Normalize(commandID)
	if err != nil {
		return empty, err
	}
	if len(strings.TrimSpace(string(resolution))) == 0 || !json.Valid(resolution) {
		return empty, errors.New("invalid stable request resolution")
	}
	action, err := json.Marshal(map[string]any{"op": "resolveRequest", "requestId": requestID, "resolution": resolution})
	if err != nil {
		return empty, err
	}
	return runtimeipc.ActionEnvelope{Namespace: row.Namespace, RuntimeInstance: row.RuntimeInstance, Epoch: epoch, RetryWindowID: retryWindowID, CommandID: commandID, Session: &runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}, Action: action}, nil
}
