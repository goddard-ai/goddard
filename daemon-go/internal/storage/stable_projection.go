package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ProjectStableTextPage applies supported runtime lifecycle, request, and text events
// to a detached hydrated session. Unsupported event kinds and native object
// deltas fail so their page cannot be acknowledged as applied. Devin ACP text
// chunks are supported; other native payloads still need their own projector. Callers must
// retain the returned columns and session for publication only after commit.
// nowSeconds, nowMillis and newMessageID supply the daemon's clock and UUIDs
// for provider-created turns and transcript messages.
func ProjectStableTextPage(columns SessionColumns, session map[string]json.RawMessage, events []json.RawMessage, nowSeconds, nowMillis uint64, newMessageID func() (string, error)) (SessionColumns, map[string]json.RawMessage, error) {
	return projectStablePage(columns, session, events, nowSeconds, nowMillis, newMessageID, nil, nil, nil)
}

// StableProjectionState belongs to one live attachment. Publish the returned
// state only with the committed session; discard it on a failed checkpoint.
type StableProjectionState struct {
	IgnoredRuntimeTurns      map[string]bool // transient, supplied by the owner for a locally held successor
	PendingReasoningNewlines uint64
	RequestThrough           uint64
	UnansweredRequests       map[string]bool
	AutoResolvedRequests     map[string]bool
	CodexThread              *string
	CodexTurn                *string
	CodexMessageItem         *string
	CodexReasoningItem       *string
	CodexReasoningIndex      uint64
	CodexCitations           map[string]string
	CodexCitationNumbers     map[string]uint64
	CodexCitationBuffer      string
	CodexCitationNext        uint64
}

// ProjectStablePage additionally handles Devin reasoning and carries the
// Rust forwarder's newline state across pages.
func ProjectStablePage(columns SessionColumns, session map[string]json.RawMessage, events []json.RawMessage, nowSeconds, nowMillis uint64, newID func() (string, error), state StableProjectionState) (SessionColumns, map[string]json.RawMessage, StableProjectionState, error) {
	original := state
	updated, candidate, err := projectStablePage(columns, session, events, nowSeconds, nowMillis, newID, &state, nil, nil)
	if err != nil {
		return updated, nil, original, err
	}
	return updated, candidate, state, err
}

func projectStablePage(columns SessionColumns, session map[string]json.RawMessage, events []json.RawMessage, nowSeconds, nowMillis uint64, newMessageID func() (string, error), projection *StableProjectionState, emitted *[]StableDriverEvent, wantsSnapshot func() bool) (SessionColumns, map[string]json.RawMessage, error) {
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
	emit := func(kind string, payload any, replayable bool) {
		if emitted != nil {
			data, _ := json.Marshal(payload)
			*emitted = append(*emitted, StableDriverEvent{Kind: kind, Payload: data, Replayable: replayable})
		}
	}
	projectFailure := func(message string, localized bool) error {
		if localized {
			emit("localizedError", map[string]any{"message": message, "i18n": map[string]any{"key": "errors.codex_thread_active_writer"}}, true)
		} else {
			emit("error", message, true)
		}
		id, err := newMessageID()
		if err != nil {
			return err
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return err
		}
		for _, existing := range messages {
			if jsonString(existing["id"]) == id {
				return errors.New("duplicate projected message identity")
			}
		}
		item := map[string]any{"id": id, "role": "system", "content": message, "created_at": nowSeconds, "streaming": false}
		if turnID != "" {
			item["turn_id"] = turnID
		}
		encoded, _ := json.Marshal(item)
		var system map[string]json.RawMessage
		_ = json.Unmarshal(encoded, &system)
		messages = append(messages, system)
		columns.Status = "failed"
		candidate["status"], _ = json.Marshal(columns.Status)
		columns.UpdatedAt = nowSeconds
		candidate["updated_at"], _ = json.Marshal(nowSeconds)
		return nil
	}
	emitSettlement := func(kind string, payload map[string]any) {
		if emitted == nil {
			return
		}
		if wantsSnapshot != nil && wantsSnapshot() {
			snapshot := cloneSession(candidate)
			snapshot["messages"], _ = json.Marshal(messages)
			snapshot["turns"], _ = json.Marshal(turns)
			if blocks != nil {
				snapshot["transcript_blocks"], _ = json.Marshal(blocks)
			}
			payload["taskSnapshot"] = snapshot
		} else if len(payload) == 0 {
			emit(kind, nil, true)
			return
		}
		emit(kind, payload, true)
	}
	for _, raw := range events {
		fields, err := strictFields(raw, "event", "sequence", "generation")
		if err != nil {
			return columns, nil, err
		}
		body, err := strictFields(fields["event"], "kind", "turnId", "delta", "result", "detail", "reason", "bytes", "requestId", "revision", "boundary", "effective")
		if err != nil {
			return columns, nil, err
		}
		if projection != nil && projection.IgnoredRuntimeTurns[jsonString(body["turnId"])] {
			switch jsonString(body["kind"]) {
			case "turnStarted", "turnDelta", "turnCompleted", "turnCancelled":
				continue
			}
		}
		var codex codexDelta
		if jsonString(body["kind"]) == "turnDelta" && columns.Provider == "codex" && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{")) {
			codex, err = projectCodexText(body["delta"], projection)
			if err != nil {
				return columns, nil, err
			}
			if codex.kind == "ignore" {
				continue
			}
			if codex.kind == "error" {
				body["kind"] = json.RawMessage(`"providerFailed"`)
				body["detail"], _ = json.Marshal(codex.text)
			}
			if codex.kind == "planUsage" {
				emit("planUsageUpdated", codex.planUsage, true)
				continue
			}
			if codex.kind == "goal" {
				emit("goalUpdated", codex.goal, true)
				var current map[string]json.RawMessage
				if raw := bytes.TrimSpace(candidate["thread_goal"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
					if json.Unmarshal(raw, &current) != nil || current == nil {
						return columns, nil, errors.New("invalid stored thread goal")
					}
				}
				managed := bytes.TrimSpace(current["managedId"])
				if len(managed) == 0 || bytes.Equal(managed, []byte("null")) {
					if codex.goal == nil {
						delete(candidate, "thread_goal")
					} else {
						candidate["thread_goal"], _ = json.Marshal(codex.goal)
					}
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			}
			if codex.kind == "title" {
				emit("autoTitleUpdated", codex.title, true)
				var prompt bool
				_ = json.Unmarshal(candidate["auto_title_is_prompt"], &prompt)
				display := "New task"
				if columns.AutoTitle != nil && strings.TrimSpace(*columns.AutoTitle) != "" {
					display = *columns.AutoTitle
				}
				if (columns.Title == "New task" || strings.TrimSpace(columns.Title) == "") && (display == "New task" || prompt) && codex.title != nil {
					title := stripInjectedPromptBlocks(*codex.title)
					if title != "" && title != "New task" {
						columns.AutoTitle = &title
						candidate["auto_title"], _ = json.Marshal(title)
						delete(candidate, "auto_title_is_prompt")
					}
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			}
			if codex.kind == "background" {
				emit("backgroundWork", codex.background, false)
				continue
			}
			if codex.kind == "command" {
				codex.activity, codex.background, err = codexCommandActivity(codex.command, codex.complete, nowMillis)
				if err != nil {
					return columns, nil, err
				}
				emit("backgroundWork", codex.background, true)
				codex.kind = "activity"
			}
			if codex.kind == "activity" {
				projection.PendingReasoningNewlines = 0
				if stopped {
					continue
				}
				if turnID == "" {
					return columns, nil, errors.New("stable activity requires an active turn")
				}
				id, err := newMessageID()
				if err != nil {
					return columns, nil, err
				}
				id, err = wireuuid.Normalize(id)
				if err != nil {
					return columns, nil, err
				}
				codex.activity["id"] = id
				emit("richActivity", codex.activity, true)
				if len(messages) > 0 {
					messages[len(messages)-1]["streaming"] = json.RawMessage("false")
				}
				blocks, err = projectStableActivity(blocks, len(messages), turnID, codex.activity)
				if err != nil {
					return columns, nil, err
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			}
			if codex.kind == "usage" {
				usage := map[string]json.RawMessage{"tokens": json.RawMessage("0")}
				if raw := bytes.TrimSpace(candidate["context_usage"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
					if json.Unmarshal(raw, &usage) != nil || usage == nil {
						return columns, nil, errors.New("invalid stored context usage")
					}
				}
				if codex.tokens != nil {
					usage["tokens"], _ = json.Marshal(*codex.tokens)
				}
				if codex.window != nil {
					usage["window"], _ = json.Marshal(*codex.window)
				}
				candidate["context_usage"], _ = json.Marshal(usage)
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				emit("usageUpdated", map[string]any{"contextTokens": codex.tokens, "contextWindow": codex.window}, true)
				continue
			}
			if codex.kind == "text" {
				body["delta"], _ = json.Marshal(codex.text)
			}
		}
		switch jsonString(body["kind"]) {
		case "sessionLive":
			emit("connected", nil, true)
			continue
		case "configActivated":
			var generation, revision *uint64
			if json.Unmarshal(fields["generation"], &generation) != nil || generation == nil || json.Unmarshal(body["revision"], &revision) != nil || revision == nil {
				return columns, nil, errors.New("invalid runtime configuration activation")
			}
			boundary := jsonString(body["boundary"])
			if !oneOf(boundary, "immediate", "nextTurn", "nextGeneration") {
				return columns, nil, errors.New("invalid runtime configuration boundary")
			}
			provider, model, effort, thread, err := stableEffectiveConfig(body["effective"])
			if err != nil {
				return columns, nil, err
			}
			if projection != nil && columns.Provider == "codex" {
				projection.CodexThread = thread
			}
			previous := decodeActivation(string(candidate["config_activation"]))
			if previous == nil || *generation > previous.Generation || (*generation == previous.Generation && *revision > previous.Revision) {
				activation, _ := json.Marshal(configActivation{Generation: *generation, Revision: *revision})
				candidate["config_activation"] = activation
				encoded := string(activation)
				columns.ConfigActivation = &encoded
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
			}
			emit("configActivated", map[string]any{"generation": *generation, "revision": *revision, "boundary": boundary, "provider": provider, "model": model, "reasoningEffort": effort}, true)
		case "requestOpened":
			if projection != nil {
				ignored, err := ignoredStableRequest(raw, projection.IgnoredRuntimeTurns)
				if err != nil {
					return columns, nil, err
				}
				if ignored {
					continue
				}
			}
			var seq uint64
			if len(fields["sequence"]) > 0 && json.Unmarshal(fields["sequence"], &seq) != nil {
				return columns, nil, errors.New("invalid runtime request sequence")
			}
			var id *string
			if json.Unmarshal(body["requestId"], &id) != nil || id == nil {
				return columns, nil, errors.New("invalid runtime request identity")
			}
			if projection != nil && seq > 0 && seq <= projection.RequestThrough && !projection.UnansweredRequests[*id] {
				continue
			}
			if projection != nil && projection.AutoResolvedRequests[*id] {
				continue
			}
			request, err := ProjectStableRequest(columns.Provider, raw)
			if err != nil {
				return columns, nil, err
			}
			if request.Kind == "error" {
				var message string
				if json.Unmarshal(request.Payload, &message) != nil {
					return columns, nil, errors.New("invalid runtime request error")
				}
				if err := projectFailure(message, false); err != nil {
					return columns, nil, err
				}
				continue
			}
			if stopped {
				continue
			}
			if emitted != nil {
				*emitted = append(*emitted, StableDriverEvent{Kind: request.Kind, Payload: request.Payload, Replayable: true})
			}
			columns.Status = "waiting"
			candidate["status"], _ = json.Marshal(columns.Status)
			columns.UpdatedAt = nowSeconds
			candidate["updated_at"], _ = json.Marshal(nowSeconds)
		case "requestAnswered":
			var id *string
			if json.Unmarshal(body["requestId"], &id) != nil || id == nil {
				return columns, nil, errors.New("invalid runtime request identity")
			}
			emit("requestSettled", map[string]any{"requestId": *id}, true)
		case "turnStarted":
			if projection != nil {
				projection.PendingReasoningNewlines = 0
			}
			if stopped {
				continue
			}
			if columns.ArchivedAt != nil {
				return columns, nil, errors.New("cannot start an archived session")
			}
			_, handoff, err := providerSwitchContext(candidate)
			if err != nil {
				return columns, nil, err
			}
			if handoff {
				delete(candidate, "pending_provider_context")
			}
			if turnID == "" {
				turnID, err = newMessageID()
				if err != nil {
					return columns, nil, err
				}
				turnID, err = wireuuid.Normalize(turnID)
				if err != nil {
					return columns, nil, err
				}
				for _, turn := range turns {
					if jsonString(turn["id"]) == turnID {
						return columns, nil, errors.New("duplicate projected turn identity")
					}
				}
				created, _ := json.Marshal(map[string]any{"id": turnID, "turn_count": len(turns) + 1, "status": "running", "provider_turn_started": false, "started_at": nowSeconds, "completed_at": nil, "checkpoint": nil})
				var turn map[string]json.RawMessage
				_ = json.Unmarshal(created, &turn)
				turns = append(turns, turn)
				columns.LastReplyAt = clonePtr(&nowSeconds)
				candidate["last_reply_at"], _ = json.Marshal(nowSeconds)
				activity := map[string]any{"at": nowMillis, "landed": false}
				if raw := candidate["work_activity"]; len(raw) > 0 && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
					var old struct {
						At           uint64 `json:"at"`
						LandConflict string `json:"land_conflict"`
					}
					if json.Unmarshal(raw, &old) != nil {
						return columns, nil, errors.New("invalid work activity")
					}
					next := old.At
					if next < math.MaxUint64 {
						next++
					}
					if next > nowMillis {
						activity["at"] = next
					}
					if old.LandConflict == "pending" {
						activity["land_conflict"] = "resolving"
					}
				}
				encoded, _ := json.Marshal(activity)
				candidate["work_activity"] = encoded
				activityColumn := string(encoded)
				columns.WorkActivity = &activityColumn
			}
			turn := turns[len(turns)-1]
			var started bool
			_ = json.Unmarshal(turn["provider_turn_started"], &started)
			if !started {
				turn["provider_turn_started"] = json.RawMessage("true")
				turn["provider_started_at"], _ = json.Marshal(nowSeconds)
			}
			emit("turnStarted", map[string]any{"turn": turn}, true)
			columns.Status = "working"
			candidate["status"], _ = json.Marshal(columns.Status)
			columns.UpdatedAt = nowSeconds
			candidate["updated_at"], _ = json.Marshal(nowSeconds)
		case "turnDelta":
			thought, isThought, err := stableACPThought(columns.Provider, body["delta"])
			if codex.kind == "reasoning" {
				thought, isThought = codex.text, true
			}
			if err != nil {
				return columns, nil, err
			}
			if isThought {
				if projection == nil {
					return columns, nil, errors.New("stable reasoning requires attachment state")
				}
				if thought == "" {
					continue
				}
				if codex.boundary {
					if projection.PendingReasoningNewlines <= math.MaxUint64-2 {
						projection.PendingReasoningNewlines += 2
					} else {
						projection.PendingReasoningNewlines = math.MaxUint64
					}
					emit("reasoningDelta", "", false)
				}
				onlyNewlines := true
				for _, c := range thought {
					if c != '\n' && c != '\r' {
						onlyNewlines = false
						break
					}
				}
				if onlyNewlines {
					count := uint64(strings.Count(thought, "\n"))
					if math.MaxUint64-projection.PendingReasoningNewlines < count {
						projection.PendingReasoningNewlines = math.MaxUint64
					} else {
						projection.PendingReasoningNewlines += count
					}
					emit("reasoningDelta", "", false)
					continue
				}
				if projection.PendingReasoningNewlines >= 2 {
					thought = "\n\n" + thought
				}
				projection.PendingReasoningNewlines = 0
				if stopped {
					continue
				}
				if turnID == "" {
					return columns, nil, errors.New("stable reasoning requires an active turn")
				}
				if len(messages) > 0 {
					messages[len(messages)-1]["streaming"] = json.RawMessage("false")
				}
				emit("reasoningDelta", thought, false)
				blocks, err = projectStableReasoning(blocks, len(messages), turnID, thought, nowSeconds, nowMillis, newMessageID)
				if err != nil {
					return columns, nil, err
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			}
			if projection != nil {
				projection.PendingReasoningNewlines = 0
			}
			if stopped {
				continue
			}
			if turnID == "" {
				return columns, nil, errors.New("stable text projection requires an active turn")
			}
			delta, shouldEmit, err := stableTextDelta(columns.Provider, body["delta"])
			if err != nil {
				return columns, nil, err
			}
			if !shouldEmit {
				continue
			}
			if codex.boundary {
				emit("textDelta", "\n\n", false)
			}
			emit("textDelta", delta, false)
			if codex.boundary {
				delta = "\n\n" + delta
			}
			boundary := false
			if len(blocks) > 0 {
				block := blocks[len(blocks)-1]
				activities, err := stableBlockActivities(block)
				if err != nil {
					return columns, nil, err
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
						stableSetBlockActivities(block, activities)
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
		case "turnCompleted", "turnCancelled":
			if projection != nil {
				projection.PendingReasoningNewlines = 0
			}
			if stopped {
				continue
			}
			success := false
			var summary string
			hasSummary := false
			if jsonString(body["kind"]) == "turnCompleted" {
				if len(body["result"]) == 0 {
					return columns, nil, errors.New("runtime completion is missing its result")
				}
				var rawResult any
				if json.Unmarshal(body["result"], &rawResult) != nil {
					return columns, nil, errors.New("invalid runtime completion result")
				}
				switch result := rawResult.(type) {
				case string:
					success = true
					summary = result
					hasSummary = true
				case map[string]any:
					success = result["status"] == "done" || result["stopReason"] == "end_turn"
					if turn, ok := result["turn"].(map[string]any); ok {
						success = success || turn["status"] == "completed"
						if failure, ok := turn["error"].(map[string]any); ok {
							summary, hasSummary = failure["message"].(string)
						}
					}
				}
			}
			var wireSummary any
			if hasSummary {
				wireSummary = summary
			}
			for _, message := range messages {
				message["streaming"] = json.RawMessage("false")
			}
			columns.LastReplyAt = clonePtr(&nowSeconds)
			candidate["last_reply_at"], _ = json.Marshal(nowSeconds)
			if turnID != "" {
				turn := turns[len(turns)-1]
				if success {
					turn["status"] = json.RawMessage(`"completed"`)
				} else {
					turn["status"] = json.RawMessage(`"failed"`)
				}
				turn["completed_at"], _ = json.Marshal(nowSeconds)
				turnID = ""
			}
			if success {
				columns.Status = "idle"
			} else {
				columns.Status = "failed"
			}
			candidate["status"], _ = json.Marshal(columns.Status)
			if !success && hasSummary {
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
				encoded, _ := json.Marshal(map[string]any{"id": id, "role": "system", "content": summary, "created_at": nowSeconds, "streaming": false})
				var message map[string]json.RawMessage
				_ = json.Unmarshal(encoded, &message)
				messages = append(messages, message)
			}
			for _, block := range blocks {
				activities, err := stableBlockActivities(block)
				if err != nil {
					return columns, nil, err
				}
				for _, item := range activities {
					item["complete"] = json.RawMessage("true")
					if raw := bytes.TrimSpace(item["reasoning"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
						var reasoning map[string]json.RawMessage
						if json.Unmarshal(raw, &reasoning) != nil || reasoning == nil {
							return columns, nil, errors.New("invalid reasoning block")
						}
						reasoning["finished_at_ms"], _ = json.Marshal(nowSeconds * 1000)
						item["reasoning"], _ = json.Marshal(reasoning)
					}
				}
				stableSetBlockActivities(block, activities)
			}
			columns.UpdatedAt = nowSeconds
			candidate["updated_at"], _ = json.Marshal(nowSeconds)
			emitSettlement("turnFinished", map[string]any{"success": success, "summary": wireSummary, "summaryI18n": nil})
		case "providerFailed", "dropped":
			var message string
			if jsonString(body["kind"]) == "providerFailed" {
				if len(body["detail"]) == 0 || bytes.Equal(bytes.TrimSpace(body["detail"]), []byte("null")) || json.Unmarshal(body["detail"], &message) != nil {
					return columns, nil, errors.New("invalid provider failure")
				}
			} else {
				var size *uint64
				if jsonString(body["reason"]) != "oversize" || json.Unmarshal(body["bytes"], &size) != nil || size == nil {
					return columns, nil, errors.New("invalid dropped runtime event")
				}
				message = fmt.Sprintf("the runtime dropped an oversized provider message (Oversize, %d bytes)", *size)
			}
			if err := projectFailure(message, codex.localizedError); err != nil {
				return columns, nil, err
			}
		case "terminated":
			reason, err := strictFields(body["reason"], "kind", "detail")
			if err != nil || !oneOf(jsonString(reason["kind"]), "requested", "exited", "interrupted", "backpressure") {
				return columns, nil, errors.New("invalid runtime termination")
			}
			if kind := jsonString(reason["kind"]); kind == "exited" || kind == "interrupted" {
				var detail string
				if len(reason["detail"]) == 0 || bytes.Equal(bytes.TrimSpace(reason["detail"]), []byte("null")) || json.Unmarshal(reason["detail"], &detail) != nil {
					return columns, nil, errors.New("invalid runtime termination")
				}
			}
			if turnID != "" {
				turn := turns[len(turns)-1]
				turn["status"] = json.RawMessage(`"interrupted"`)
				turn["interruption"] = json.RawMessage(`"provider"`)
				turn["completed_at"], _ = json.Marshal(nowSeconds)
				columns.LastReplyAt = clonePtr(&nowSeconds)
				candidate["last_reply_at"], _ = json.Marshal(nowSeconds)
				turnID = ""
			}
			if oneOf(columns.Status, "connecting", "working", "waiting", "background") {
				columns.Status = "failed"
				candidate["status"], _ = json.Marshal(columns.Status)
			}
			columns.UpdatedAt = nowSeconds
			candidate["updated_at"], _ = json.Marshal(nowSeconds)
			emitSettlement("processExited", map[string]any{})
		default:
			return columns, nil, errors.New("unsupported stable runtime event")
		}
	}
	candidate["messages"], _ = json.Marshal(messages)
	candidate["turns"], _ = json.Marshal(turns)
	if blocks != nil {
		candidate["transcript_blocks"], _ = json.Marshal(blocks)
	}
	return columns, candidate, nil
}

func stableBlockActivities(block map[string]json.RawMessage) ([]map[string]json.RawMessage, error) {
	content, err := strictFields(block["content"], "kind", "data")
	if err != nil || jsonString(content["kind"]) != "activities" {
		return nil, errors.New("invalid stable transcript block")
	}
	var activities []map[string]json.RawMessage
	if len(content["data"]) == 0 || bytes.Equal(bytes.TrimSpace(content["data"]), []byte("null")) || json.Unmarshal(content["data"], &activities) != nil {
		return nil, errors.New("invalid stable transcript activities")
	}
	return activities, nil
}

func stableSetBlockActivities(block map[string]json.RawMessage, activities []map[string]json.RawMessage) {
	block["content"], _ = json.Marshal(map[string]any{"kind": "activities", "data": activities})
}

// stableTextDelta implements the ACP agent-message chunk path used by Devin.
// Other native updates include tools, reasoning and metadata and must not be
// silently consumed until their effects are ported.
func stableTextDelta(provider string, raw json.RawMessage) (string, bool, error) {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 || bytes.Equal(trimmed, []byte("null")) {
		return "", false, errors.New("missing runtime delta")
	}
	var text string
	if trimmed[0] == '"' {
		if json.Unmarshal(trimmed, &text) != nil {
			return "", false, errors.New("invalid runtime text delta")
		}
		return text, true, nil
	}
	if provider != "devin" {
		return "", false, errors.New("native runtime delta is not yet supported")
	}
	fields, err := strictFields(trimmed, "sessionUpdate", "content")
	if err != nil || jsonString(fields["sessionUpdate"]) != "agent_message_chunk" {
		return "", false, errors.New("native runtime delta is not yet supported")
	}
	content, err := strictFields(fields["content"], "type", "text")
	if err != nil || jsonString(content["type"]) != "text" || len(content["text"]) == 0 || bytes.Equal(bytes.TrimSpace(content["text"]), []byte("null")) || json.Unmarshal(content["text"], &text) != nil {
		return "", false, errors.New("invalid ACP text chunk")
	}
	return text, text != "", nil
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

func stableACPThought(provider string, raw json.RawMessage) (string, bool, error) {
	trimmed := bytes.TrimSpace(raw)
	if provider != "devin" || len(trimmed) == 0 || trimmed[0] != '{' {
		return "", false, nil
	}
	fields, err := strictFields(trimmed, "sessionUpdate", "content")
	if err != nil {
		return "", false, err
	}
	if jsonString(fields["sessionUpdate"]) != "agent_thought_chunk" {
		return "", false, nil
	}
	content, err := strictFields(fields["content"], "type", "text")
	var text string
	if err != nil || jsonString(content["type"]) != "text" || len(content["text"]) == 0 || bytes.Equal(bytes.TrimSpace(content["text"]), []byte("null")) || json.Unmarshal(content["text"], &text) != nil {
		return "", true, errors.New("invalid ACP reasoning chunk")
	}
	return text, true, nil
}

func projectStableReasoning(blocks []map[string]json.RawMessage, messageCount int, turnID, delta string, nowSeconds, nowMillis uint64, newID func() (string, error)) ([]map[string]json.RawMessage, error) {
	var activities []map[string]json.RawMessage
	var block map[string]json.RawMessage
	if len(blocks) > 0 {
		last := blocks[len(blocks)-1]
		var after uint64
		if json.Unmarshal(last["after_message"], &after) != nil {
			return nil, errors.New("invalid transcript boundary")
		}
		if jsonString(last["turn_id"]) == turnID && after == uint64(messageCount) {
			block = last
			var err error
			activities, err = stableBlockActivities(block)
			if err != nil {
				return nil, err
			}
		}
	}
	if len(activities) > 0 {
		item := activities[len(activities)-1]
		if raw := bytes.TrimSpace(item["reasoning"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			var reasoning map[string]json.RawMessage
			if json.Unmarshal(raw, &reasoning) != nil || reasoning == nil {
				return nil, errors.New("invalid reasoning block")
			}
			content := jsonString(reasoning["content"])
			reasoning["content"], _ = json.Marshal(content + delta)
			reasoning["finished_at_ms"], _ = json.Marshal(nowMillis)
			item["reasoning"], _ = json.Marshal(reasoning)
			stableSetBlockActivities(block, activities)
			return blocks, nil
		}
	}
	id, err := newID()
	if err != nil {
		return nil, err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	for _, existingBlock := range blocks {
		existing, err := stableBlockActivities(existingBlock)
		if err != nil {
			return nil, err
		}
		for _, item := range existing {
			if jsonString(item["id"]) == id {
				return nil, errors.New("duplicate projected activity identity")
			}
		}
	}
	encoded, _ := json.Marshal(map[string]any{"id": id, "source_id": nil, "kind": "reasoning", "title": "Reasoning", "detail": nil, "failed": false, "complete": false, "reasoning": map[string]any{"content": delta, "started_at_ms": nowSeconds * 1000, "finished_at_ms": 0}})
	var item map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &item)
	if block == nil {
		block = map[string]json.RawMessage{}
		block["after_message"], _ = json.Marshal(messageCount)
		block["turn_id"], _ = json.Marshal(turnID)
		activities = []map[string]json.RawMessage{}
		blocks = append(blocks, block)
	}
	activities = append(activities, item)
	stableSetBlockActivities(block, activities)
	return blocks, nil
}
