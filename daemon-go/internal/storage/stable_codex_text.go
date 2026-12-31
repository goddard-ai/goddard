package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"strings"
)

type codexDelta struct {
	kind, text     string
	boundary       bool
	tokens         *uint64
	window         *uint64
	activity       map[string]any
	command        json.RawMessage
	collaboration  json.RawMessage
	complete       bool
	background     map[string]any
	title          *string
	planUsage      map[string]any
	goal           map[string]any
	localizedError bool
}

// projectCodexText handles the native stream shapes whose full transcript
// effects are implemented. Other methods fail closed instead of being acked.
func projectCodexText(raw json.RawMessage, state *StableProjectionState) (codexDelta, error) {
	var out codexDelta
	if state == nil {
		return out, errors.New("Codex native projection requires attachment state")
	}
	fields, err := strictFields(raw, "id", "method", "params")
	if err != nil {
		return out, err
	}
	if _, ok := fields["id"]; ok {
		return out, errors.New("unsupported Codex native request event")
	}
	method := jsonString(fields["method"])
	if method == "" {
		return out, errors.New("invalid Codex native notification method")
	}
	// The Rust native projector learns the active turn before dispatching any
	// notification, including notifications with no transcript effect.
	if params, err := strictFields(fields["params"], "threadId", "turnId"); err == nil {
		var thread, turn *string
		if json.Unmarshal(params["threadId"], &thread) != nil {
			thread = nil
		}
		if json.Unmarshal(params["turnId"], &turn) != nil {
			turn = nil
		}
		matching := (thread == nil && state.CodexThread == nil) || (thread != nil && state.CodexThread != nil && *thread == *state.CodexThread)
		if matching && turn != nil && state.CodexTurn == nil {
			state.CodexTurn = turn
		}
	}
	if oneOf(method, "error", "warning", "mcpServer/startupStatus/updated") {
		return codexDiagnostic(method, fields["params"]), nil
	}
	// The host retains this notice as reconciliation evidence. The Rust
	// native projector produces no driver event for it.
	if method == "serverRequest/resolved" {
		out.kind = "ignore"
		return out, nil
	}
	if method == "account/rateLimits/updated" {
		out.planUsage = codexPlanUsage(fields["params"])
		if out.planUsage == nil {
			out.kind = "ignore"
		} else {
			out.kind = "planUsage"
		}
		return out, nil
	}
	if method == "thread/name/updated" {
		params, err := strictFields(fields["params"], "threadId", "threadName")
		if err != nil {
			return out, errors.New("invalid Codex title notification")
		}
		var thread *string
		if json.Unmarshal(params["threadId"], &thread) != nil {
			thread = nil
		}
		if (thread == nil) != (state.CodexThread == nil) || (thread != nil && *thread != *state.CodexThread) {
			out.kind = "ignore"
			return out, nil
		}
		if json.Unmarshal(params["threadName"], &out.title) != nil {
			out.title = nil
		}
		out.kind = "title"
		return out, nil
	}
	if method == "thread/goal/updated" || method == "thread/goal/cleared" {
		params, err := strictFields(fields["params"], "threadId", "goal")
		if err != nil {
			return out, errors.New("invalid Codex goal notification")
		}
		var thread *string
		if json.Unmarshal(params["threadId"], &thread) != nil {
			thread = nil
		}
		if (thread == nil) != (state.CodexThread == nil) || (thread != nil && *thread != *state.CodexThread) {
			out.kind = "ignore"
			return out, nil
		}
		if method == "thread/goal/updated" {
			var ok bool
			out.goal, ok = decodeThreadGoal(params["goal"])
			if !ok {
				out.kind = "ignore"
				return out, nil
			}
		}
		out.kind = "goal"
		return out, nil
	}
	if method == "thread/tokenUsage/updated" {
		params, err := strictFields(fields["params"], "threadId", "tokenUsage")
		if err != nil {
			return out, errors.New("invalid Codex usage notification")
		}
		var thread *string
		if json.Unmarshal(params["threadId"], &thread) == nil && thread != nil && (state.CodexThread == nil || *thread != *state.CodexThread) {
			out.kind = "ignore"
			return out, nil
		}
		usage, err := strictFields(params["tokenUsage"], "last", "modelContextWindow")
		if err != nil {
			out.kind = "ignore"
			return out, nil
		}
		last, _ := strictFields(usage["last"], "totalTokens")
		var tokens, window uint64
		if json.Unmarshal(last["totalTokens"], &tokens) == nil && tokens > 0 {
			out.tokens = &tokens
		}
		if json.Unmarshal(usage["modelContextWindow"], &window) == nil && window > 0 {
			out.window = &window
		}
		if out.tokens == nil && out.window == nil {
			out.kind = "ignore"
		} else {
			out.kind = "usage"
		}
		return out, nil
	}
	if !strings.HasPrefix(method, "turn/") && !strings.HasPrefix(method, "item/") {
		// Remaining methods fall through the Rust native handler without an
		// event. Requests with IDs were rejected above and stay host-owned.
		out.kind = "ignore"
		return out, nil
	}
	params, err := strictFields(fields["params"], "threadId", "turnId", "turn", "itemId", "item", "delta", "summaryIndex", "contentIndex")
	if err != nil {
		return out, errors.New("invalid Codex native notification")
	}
	var thread *string
	if json.Unmarshal(params["threadId"], &thread) != nil || thread == nil || state.CodexThread == nil || *thread != *state.CodexThread {
		out.kind = "ignore"
		return out, nil
	}
	if strings.HasPrefix(method, "item/") {
		var nativeTurn *string
		if json.Unmarshal(params["turnId"], &nativeTurn) != nil {
			nativeTurn = nil
		}
		if nativeTurn != nil && (state.CodexTurn == nil || *state.CodexTurn != *nativeTurn) {
			out.kind = "ignore"
			return out, nil
		}
	}
	switch method {
	case "turn/started":
		turn, _ := strictFields(params["turn"], "id")
		var native *string
		if json.Unmarshal(turn["id"], &native) == nil && native != nil {
			state.CodexTurn = native
		}
		state.CodexMessageItem = nil
		state.CodexReasoningItem = nil
		state.CodexReasoningIndex = 0
		state.CodexCitations = nil
		state.CodexCitationNumbers = nil
		state.CodexCitationBuffer = ""
		state.CodexCitationNext = 1
		// The stable host emits the canonical turnStarted separately; the
		// native notification only initializes the provider parser.
		out.kind = "ignore"
	case "turn/completed":
		turn, err := strictFields(params["turn"], "id")
		if err != nil {
			out.kind = "ignore"
			return out, nil
		}
		var native *string
		if json.Unmarshal(turn["id"], &native) != nil || native == nil || state.CodexTurn == nil || *native != *state.CodexTurn {
			out.kind = "ignore"
			return out, nil
		}
		state.CodexTurn = nil
		state.CodexCitationBuffer = ""
		out.kind = "ignore"
	case "item/started", "item/completed":
		item, err := strictFields(params["item"], "type", "id")
		if err != nil {
			return out, errors.New("invalid Codex item")
		}
		if jsonString(item["type"]) == "imageGeneration" {
			out.kind = "activity"
			out.activity, err = codexGenerationActivity(params["item"], method == "item/completed")
			return out, err
		}
		if jsonString(item["type"]) == "contextCompaction" {
			out.kind = "activity"
			out.activity = codexCompactionActivity(item["id"], method == "item/completed")
			return out, nil
		}
		if kind := jsonString(item["type"]); oneOf(kind, "mcpToolCall", "dynamicToolCall", "collabAgentToolCall", "plan") {
			if kind == "collabAgentToolCall" {
				out.collaboration = params["item"]
			}
			out.activity, err = codexMCPActivity(params["item"], method == "item/completed")
			if err != nil {
				return out, err
			}
			out.kind = "activity"
			return out, nil
		}
		if jsonString(item["type"]) == "fileChange" {
			out.activity, err = codexFileChangeActivity(params["item"], method == "item/completed")
			if err != nil {
				return out, err
			}
			out.kind = "activity"
			return out, nil
		}
		if jsonString(item["type"]) == "webSearch" {
			out.activity, err = codexSearchActivity(params["item"], method == "item/completed", state)
			if err != nil {
				return out, err
			}
			out.kind = "activity"
			return out, nil
		}
		if jsonString(item["type"]) == "commandExecution" {
			out.kind, out.command, out.complete = "command", params["item"], method == "item/completed"
			return out, nil
		}
		if !oneOf(jsonString(item["type"]), "agentMessage", "reasoning", "userMessage") {
			return out, errors.New("unsupported Codex native item")
		}
		out.kind = "ignore"
	case "item/commandExecution/outputDelta":
		var id, delta *string
		if json.Unmarshal(params["itemId"], &id) != nil || id == nil || json.Unmarshal(params["delta"], &delta) != nil || delta == nil || *delta == "" {
			out.kind = "ignore"
			return out, nil
		}
		out.kind = "background"
		out.background = map[string]any{"type": "outputDelta", "key": map[string]any{"kind": "process", "providerId": *id}, "delta": *delta}
	case "item/agentMessage/delta":
		var text *string
		if json.Unmarshal(params["delta"], &text) != nil || text == nil {
			return out, errors.New("invalid Codex text delta")
		}
		rewritten := codexRewriteCitations(*text, state)
		if rewritten == "" {
			out.kind = "ignore"
			return out, nil
		}
		if rawID := bytes.TrimSpace(params["itemId"]); len(rawID) > 0 && !bytes.Equal(rawID, []byte("null")) {
			var item string
			if json.Unmarshal(rawID, &item) == nil {
				out.boundary = state.CodexMessageItem != nil && *state.CodexMessageItem != item
				state.CodexMessageItem = &item
			}
		}
		out.kind, out.text = "text", rewritten
	case "item/reasoning/summaryTextDelta", "item/reasoning/textDelta":
		var text *string
		if json.Unmarshal(params["delta"], &text) != nil || text == nil {
			return out, errors.New("invalid Codex reasoning delta")
		}
		if *text == "" {
			out.kind = "ignore"
			return out, nil
		}
		rawIndex, ok := params["summaryIndex"]
		if !ok {
			rawIndex = params["contentIndex"]
		}
		var index uint64
		if len(rawIndex) > 0 && json.Unmarshal(rawIndex, &index) == nil && !bytes.Equal(bytes.TrimSpace(rawIndex), []byte("null")) {
			item := jsonString(params["itemId"])
			out.boundary = state.CodexReasoningItem != nil && (*state.CodexReasoningItem != item || state.CodexReasoningIndex != index)
			state.CodexReasoningItem = &item
			state.CodexReasoningIndex = index
		}
		out.kind, out.text = "reasoning", *text
	default:
		out.kind = "ignore"
	}
	return out, nil
}

func codexCompactionActivity(rawID json.RawMessage, complete bool) map[string]any {
	title, key := "Compacting context", "activity.compacting_context"
	if complete {
		title, key = "Compacted context", "activity.compacted_context"
	}

	activity := map[string]any{
		"source_id": nil, "kind": "tool", "title": title, "title_i18n": map[string]string{"key": key},
		"detail": nil, "failed": false, "complete": complete,
	}
	var id *string
	if json.Unmarshal(rawID, &id) == nil && id != nil {
		activity["source_id"] = *id
	}
	return activity
}
