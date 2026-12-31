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
	employeeSteer               func(id, turn, message string) (employeeSteer, error) // scoped to the page transaction
	IgnoredRuntimeTurns         map[string]bool                                       // transient, supplied by the owner for a locally held successor
	SettledRuntimeTurns         map[string]bool                                       // checkpointed terminal runtime turns
	RuntimeTurnProducts         map[string]string
	NewRuntimeTurnProducts      map[string]string // committed with this page, then cleared
	HistoricalChanged           bool              // this page requires a committed transcript revision
	ReasoningPending            map[string]uint8  // committed newline boundary per owned runtime turn
	ReasoningPendingChanges     map[string]uint8  // checkpoint writes; zero removes a boundary
	CodexReasoningCursors       map[string]stableCodexReasoningCursor
	CodexTextCursors            map[string]stableCodexTextCursor
	CodexTextCursorChanges      map[string]*stableCodexTextCursor
	CodexTextCursorObserved     map[string]bool // host turns seen in this page
	ActiveCodexTextTurn         string
	ACPState                    *stableACPState
	ACPStateChanged             bool
	CodexReasoningCursorChanges map[string]stableCodexReasoningCursor
	PendingReasoningNewlines    uint64
	ActiveReasoningTurn         string // transient owner of the in-memory newline buffer
	RequestThrough              uint64
	UnansweredRequests          map[string]bool
	// Each value is the host high-water observed when answer delivery became
	// unresolved; only later committed evidence can retire the fence.
	UnsettledAnswers     map[string]uint64
	AutoResolvedRequests autoApprovalResults
	CodexThread          *string
	CodexTurn            *string
	CodexMessageItem     *string
	CodexReasoningItem   *string
	CodexReasoningIndex  uint64
	CodexCitations       map[string]string
	CodexCitationNumbers map[string]uint64
	CodexCitationBuffer  string
	CodexCitationNext    uint64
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
	if projection != nil && projection.SettledRuntimeTurns != nil {
		settled := make(map[string]bool, len(projection.SettledRuntimeTurns))
		for turn, value := range projection.SettledRuntimeTurns {
			settled[turn] = value
		}
		projection.SettledRuntimeTurns = settled
	}
	if projection != nil && projection.UnsettledAnswers != nil {
		copy := make(map[string]uint64, len(projection.UnsettledAnswers))
		for id, through := range projection.UnsettledAnswers {
			copy[id] = through
		}
		projection.UnsettledAnswers = copy
	}
	if projection != nil && projection.RuntimeTurnProducts != nil {
		products := make(map[string]string, len(projection.RuntimeTurnProducts))
		for turn, product := range projection.RuntimeTurnProducts {
			products[turn] = product
		}
		projection.RuntimeTurnProducts = products
		projection.NewRuntimeTurnProducts = make(map[string]string)
	}
	if projection != nil {
		pending := make(map[string]uint8, len(projection.ReasoningPending))
		for turn, count := range projection.ReasoningPending {
			pending[turn] = count
		}
		projection.ReasoningPending = pending
		projection.ReasoningPendingChanges = make(map[string]uint8)
		cursors := make(map[string]stableCodexReasoningCursor, len(projection.CodexReasoningCursors))
		for turn, cursor := range projection.CodexReasoningCursors {
			cursors[turn] = cursor
		}
		projection.CodexReasoningCursors = cursors
		projection.CodexReasoningCursorChanges = make(map[string]stableCodexReasoningCursor)
		textCursors := make(map[string]stableCodexTextCursor, len(projection.CodexTextCursors))
		for turn, cursor := range projection.CodexTextCursors {
			textCursors[turn] = cursor
		}
		projection.CodexTextCursors = textCursors
		projection.CodexTextCursorChanges = make(map[string]*stableCodexTextCursor)
		projection.CodexTextCursorObserved = make(map[string]bool)
		projection.ACPState = cloneStableACPState(projection.ACPState)
		projection.ACPStateChanged = false
		projection.HistoricalChanged = false
	}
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
	clearReasoningPending := func(runtime string) {
		if projection != nil && projection.ReasoningPending[runtime] != 0 {
			delete(projection.ReasoningPending, runtime)
			projection.ReasoningPendingChanges[runtime] = 0
		}
	}
	saveActiveReasoningPending := func(runtime, product string, count uint64) error {
		if projection == nil {
			return nil
		}
		if product == "" || projection.RuntimeTurnProducts[runtime] != product {
			if count != 0 && projection.RuntimeTurnProducts != nil {
				return errors.New("active reasoning boundary lacks turn ownership")
			}
			return nil
		}
		if count > 2 {
			count = 2
		}
		if projection.ReasoningPending[runtime] == uint8(count) {
			return nil
		}
		if count == 0 {
			delete(projection.ReasoningPending, runtime)
		} else {
			projection.ReasoningPending[runtime] = uint8(count)
		}
		projection.ReasoningPendingChanges[runtime] = uint8(count)
		return nil
	}
	emit := func(kind string, payload any, replayable bool) {
		if emitted != nil {
			data, _ := json.Marshal(payload)
			*emitted = append(*emitted, StableDriverEvent{Kind: kind, Payload: data, Replayable: replayable})
		}
	}
	historicalDirty := false
	historicalFull := false
	var historicalChanges []stableHistoricalTextChange
	changePositions := make(map[string]int)
	flushHistorical := func() {
		if !historicalDirty {
			return
		}
		historicalDirty = false
		if historicalFull {
			historicalChanges = nil
			historicalFull = false
		}
		if projection != nil {
			projection.HistoricalChanged = true
		}
		if emitted == nil {
			historicalChanges = nil
			clear(changePositions)
			return
		}
		snapshot := cloneSession(candidate)
		snapshot["messages"], _ = json.Marshal(messages)
		snapshot["turns"], _ = json.Marshal(turns)
		if blocks != nil {
			snapshot["transcript_blocks"], _ = json.Marshal(blocks)
		}
		delete(snapshot, "runtime_event_cursor")
		// The hub chooses a bounded invalidation for opted-in clients and a
		// compatible snapshot for older clients. This internal kind is never
		// sent directly on the wire.
		emit("historicalTranscriptSnapshot", map[string]any{"session": snapshot, "detail": true, "settle": false, "historicalUpdates": historicalChanges}, false)
		historicalChanges = nil
		clear(changePositions)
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
	projectGoal := func(goal map[string]any) error {
		emit("goalUpdated", goal, true)
		var current map[string]json.RawMessage
		if raw := bytes.TrimSpace(candidate["thread_goal"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			if json.Unmarshal(raw, &current) != nil || current == nil {
				return errors.New("invalid stored thread goal")
			}
		}
		managed := bytes.TrimSpace(current["managedId"])
		if len(managed) == 0 || bytes.Equal(managed, []byte("null")) {
			if goal == nil {
				delete(candidate, "thread_goal")
			} else {
				candidate["thread_goal"], _ = json.Marshal(goal)
			}
		}
		columns.UpdatedAt = nowSeconds
		candidate["updated_at"], _ = json.Marshal(nowSeconds)
		return nil
	}
	for _, raw := range events {
		fields, err := strictFields(raw, "event", "sequence", "generation")
		if err != nil {
			return columns, nil, err
		}
		body, err := strictFields(fields["event"], "kind", "threadId", "goal", "deliveryId", "hidden", "message", "turnId", "delta", "result", "detail", "reason", "bytes", "requestId", "revision", "boundary", "effective")
		if err != nil {
			return columns, nil, err
		}
		if jsonString(body["kind"]) == "goalUpdated" {
			if columns.Provider != "codex" || projection == nil || projection.CodexThread == nil || *projection.CodexThread == "" || *projection.CodexThread != jsonString(body["threadId"]) {
				continue
			}
			var goal map[string]any
			if !bytes.Equal(bytes.TrimSpace(body["goal"]), []byte("null")) {
				var ok bool
				goal, ok = decodeThreadGoal(body["goal"])
				if !ok {
					continue
				}
			}
			if err := projectGoal(goal); err != nil {
				return columns, nil, err
			}
			continue
		}
		turn := jsonString(body["turnId"])
		if jsonString(body["kind"]) == "userSteerAccepted" {
			id, err := wireuuid.Normalize(jsonString(body["deliveryId"]))
			var hidden *bool
			var text *string
			if err != nil || id == "00000000-0000-0000-0000-000000000000" || !userSteerProvider(columns.Provider) || projection == nil || projection.RuntimeTurnProducts[turn] == "" || json.Unmarshal(body["hidden"], &hidden) != nil || hidden == nil || json.Unmarshal(body["message"], &text) != nil || text == nil {
				return columns, nil, errors.New("invalid user steer acceptance")
			}
			var submission, sender *string
			var report map[string]any
			if !*hidden || columns.BossManaged {
				submission = &id
				if columns.BossManaged {
					if projection.employeeSteer == nil {
						return columns, nil, errors.New("employee steer receipt unavailable")
					}
					receipt, err := projection.employeeSteer(id, projection.RuntimeTurnProducts[turn], *text)
					if err != nil {
						return columns, nil, err
					}
					if *hidden != (receipt.Report != "") {
						return columns, nil, errors.New("employee steer visibility changed")
					}
					if *hidden {
						trigger, ok := decodeReportTrigger([]byte(receipt.Report))
						if !ok || !receipt.Control || trigger["eventId"] != id || trigger["employee"] != receipt.Sender || trigger["boundary"] != "opening" {
							return columns, nil, errors.New("employee steer trigger changed")
						}
						trigger["boundary"] = "steer"
						report = trigger
					}
					text = &receipt.Prompt
					if receipt.Control {
						submission = nil
					}
					if receipt.Sender != "" {
						sender = &receipt.Sender
					}
				}
				candidate["messages"], _ = json.Marshal(messages)
				candidate["turns"], _ = json.Marshal(turns)
				columns, candidate, err = projectAcceptedUserSteer(columns, candidate, id, *text, projection.RuntimeTurnProducts[turn], sender, report, nowSeconds, nowMillis)
				if err != nil {
					return columns, nil, err
				}
				if err = json.Unmarshal(candidate["messages"], &messages); err != nil {
					return columns, nil, err
				}
			}
			emit("steerAccepted", map[string]any{"submissionId": submission, "message": *text, "sentByTask": sender, "hidden": *hidden, "reportTrigger": report}, true)
			if report != nil {
				queue, err := agentQueueEntries(candidate)
				if err != nil {
					return columns, nil, err
				}
				emit("queuedMessagesChanged", map[string]any{"messages": queue}, true)
			}
			continue
		}
		sessionScopedACP := false
		if stableACPProvider(columns.Provider) && jsonString(body["kind"]) == "turnDelta" && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{")) {
			update, err := strictFields(body["delta"], "sessionUpdate")
			if err != nil {
				return columns, nil, err
			}
			sessionScopedACP = oneOf(jsonString(update["sessionUpdate"]), "usage_update", "available_commands_update", "session_info_update", "current_mode_update", "config_option_update")
		}
		isHistoricalDelta := projection != nil && projection.SettledRuntimeTurns[turn] && !projection.IgnoredRuntimeTurns[turn] && jsonString(body["kind"]) == "turnDelta" && !sessionScopedACP
		if !isHistoricalDelta {
			flushHistorical()
		}
		if projection != nil && projection.IgnoredRuntimeTurns[turn] {
			switch jsonString(body["kind"]) {
			case "turnCompleted", "turnCancelled":
				if cursor, ok := projection.CodexTextCursors[turn]; ok && cursor.Buffer != "" {
					cursor.Buffer = ""
					projection.CodexTextCursors[turn] = cursor
					projection.CodexTextCursorChanges[turn] = &cursor
					projection.CodexTextCursorObserved[turn] = true
				}
				clearReasoningPending(turn)
				if projection.ActiveReasoningTurn == turn {
					projection.ActiveReasoningTurn = ""
					projection.PendingReasoningNewlines = 0
				}
				continue
			case "turnStarted", "turnDelta":
				continue
			}
		}
		if projection != nil && projection.SettledRuntimeTurns != nil {
			turn := jsonString(body["turnId"])
			kind := jsonString(body["kind"])
			if projection.SettledRuntimeTurns[turn] && !sessionScopedACP {
				if kind == "turnDelta" {
					product := projection.RuntimeTurnProducts[turn]
					if product == "" {
						return columns, nil, errors.New("late output for a settled runtime turn requires reconciliation")
					}
					var thought, delta string
					var isThought, present bool
					codexNative := columns.Provider == "codex" && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{"))
					if codexNative {
						var boundary bool
						thought, boundary, isThought, err = projectHistoricalCodexReasoning(body["delta"], projection, turn)
						if err != nil {
							return columns, nil, err
						}
						if isThought && boundary {
							projection.ReasoningPending[turn] = 2
							projection.ReasoningPendingChanges[turn] = 2
						}
						if !isThought {
							delta, present, err = projectHistoricalCodexText(body["delta"], projection, turn)
							if err != nil {
								return columns, nil, err
							}
						}
						if !isThought && !present {
							var background []map[string]any
							blocks, background, err = updateHistoricalCodexActivity(turns, messages, blocks, product, turn, body["delta"], projection, nowMillis, newMessageID)
							if err != nil {
								return columns, nil, err
							}
							for _, work := range background {
								emit("backgroundWork", work, true)
							}
							if projection.ReasoningPending[turn] != 0 {
								delete(projection.ReasoningPending, turn)
								projection.ReasoningPendingChanges[turn] = 0
							}
							columns.UpdatedAt = nowSeconds
							candidate["updated_at"], _ = json.Marshal(nowSeconds)
							historicalDirty, historicalFull = true, true
							continue
						}
					} else {
						thought, isThought, err = stableACPThought(columns.Provider, body["delta"])
						if err != nil {
							return columns, nil, errors.New("late structured output requires reconciliation")
						}
					}
					if isThought {
						if thought == "" {
							continue
						}
						if strings.Trim(thought, "\r\n") == "" {
							count := int(projection.ReasoningPending[turn]) + strings.Count(thought, "\n")
							if count > 2 {
								count = 2
							}
							if count > 0 {
								projection.ReasoningPending[turn] = uint8(count)
								projection.ReasoningPendingChanges[turn] = uint8(count)
							}
							continue
						}
						if projection.ReasoningPending[turn] >= 2 {
							thought = "\n\n" + thought
						}
						if projection.ReasoningPending[turn] != 0 {
							delete(projection.ReasoningPending, turn)
							projection.ReasoningPendingChanges[turn] = 0
						}
						blocks, err = appendStableHistoricalReasoning(turns, messages, blocks, product, thought, nowSeconds, nowMillis, newMessageID)
						if err != nil {
							return columns, nil, err
						}
						columns.UpdatedAt = nowSeconds
						candidate["updated_at"], _ = json.Marshal(nowSeconds)
						historicalDirty, historicalFull = true, true
						continue
					}
					if !codexNative {
						delta, present, err = stableTextDelta(columns.Provider, body["delta"])
						if err != nil {
							return columns, nil, errors.New("late structured output requires reconciliation")
						}
					}
					if !present || delta == "" {
						continue
					}
					if projection.ReasoningPending[turn] != 0 {
						delete(projection.ReasoningPending, turn)
						projection.ReasoningPendingChanges[turn] = 0
					}
					var change stableHistoricalTextChange
					messages, blocks, err = insertStableHistoricalText(turns, messages, blocks, product, delta, nowSeconds, newMessageID, &change)
					if err != nil {
						return columns, nil, err
					}
					if index, ok := changePositions[change.MessageID]; ok {
						historicalChanges[index].Inserted = historicalChanges[index].Inserted || change.Inserted
					} else {
						changePositions[change.MessageID] = len(historicalChanges)
						historicalChanges = append(historicalChanges, change)
					}
					columns.UpdatedAt = nowSeconds
					candidate["updated_at"], _ = json.Marshal(nowSeconds)
					historicalDirty = true
					continue
				}
				if kind == "turnStarted" || kind == "turnCompleted" || kind == "turnCancelled" {
					continue
				}
			}
			if kind == "turnCompleted" || kind == "turnCancelled" {
				projection.SettledRuntimeTurns[turn] = true
			}
		}
		if projection != nil && jsonString(body["kind"]) == "turnDelta" && turnID != "" && projection.RuntimeTurnProducts[turn] == turnID && projection.ActiveReasoningTurn != turn {
			projection.PendingReasoningNewlines = uint64(projection.ReasoningPending[turn])
			projection.ActiveReasoningTurn = turn
		}
		var codex codexDelta
		if jsonString(body["kind"]) == "turnDelta" && columns.Provider == "codex" && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{")) {
			// The host turn on this validated event is already durable evidence,
			// even before its canonical turnStarted associates a product turn.
			id, turnErr := wireuuid.Normalize(turn)
			ownedTextTurn := projection != nil && turnErr == nil && id == turn
			if projection != nil && projection.RuntimeTurnProducts != nil && !ownedTextTurn {
				return columns, nil, errors.New("invalid Codex runtime turn identity")
			}
			if ownedTextTurn {
				projection.CodexTextCursorObserved[turn] = true
			}
			if ownedTextTurn && projection.ActiveCodexTextTurn != turn {
				if _, ok := projection.CodexTextCursors[turn]; !ok && projection.ActiveCodexTextTurn != "" {
					projection.CodexTurn, projection.CodexMessageItem = nil, nil
					projection.CodexCitations, projection.CodexCitationNumbers = nil, nil
					projection.CodexCitationBuffer, projection.CodexCitationNext = "", 1
				}
				if cursor, ok := projection.CodexTextCursors[turn]; ok && (projection.CodexThread == nil || *projection.CodexThread != cursor.Thread) {
					return columns, nil, errors.New("Codex text cursor thread changed")
				}
				if cursor, ok := projection.CodexTextCursors[turn]; ok && projection.CodexThread != nil && *projection.CodexThread == cursor.Thread {
					if reasoning, ok := projection.CodexReasoningCursors[turn]; ok && (reasoning.Thread != cursor.Thread || reasoning.NativeTurn != cursor.NativeTurn) {
						return columns, nil, errors.New("Codex parser cursor ownership changed")
					}
					projection.CodexTurn = &cursor.NativeTurn
					projection.CodexMessageItem = cursor.MessageItem
					projection.CodexCitations, projection.CodexCitationNumbers = cursor.Citations, cursor.Numbers
					projection.CodexCitationBuffer, projection.CodexCitationNext = cursor.Buffer, cursor.Next
				}
				projection.ActiveCodexTextTurn = turn
			}
			// A replacement owner has no live parser memory. Restore only the
			// cursor bound to this active product turn and matching host thread.
			if projection != nil && turnID != "" && projection.RuntimeTurnProducts[turn] == turnID && projection.CodexReasoningItem == nil {
				if cursor, ok := projection.CodexReasoningCursors[turn]; ok && projection.CodexThread != nil && *projection.CodexThread == cursor.Thread && (projection.CodexTurn == nil || *projection.CodexTurn == cursor.NativeTurn) {
					projection.CodexTurn = &cursor.NativeTurn
					projection.CodexReasoningItem = &cursor.Item
					projection.CodexReasoningIndex = cursor.Index
				}
			}
			var previousNativeTurn *string
			if projection != nil {
				previousNativeTurn = projection.CodexTurn
			}
			codex, err = projectCodexText(body["delta"], projection)
			if err != nil {
				return columns, nil, err
			}
			if ownedTextTurn && previousNativeTurn != nil && projection.CodexTurn == nil {
				if cursor, ok := projection.CodexTextCursors[turn]; ok && cursor.Buffer != "" {
					cursor.Buffer = ""
					projection.CodexTextCursors[turn] = cursor
					projection.CodexTextCursorChanges[turn] = &cursor
				}
			}
			if ownedTextTurn && projection.CodexThread != nil && projection.CodexTurn != nil && *projection.CodexThread != "" && *projection.CodexTurn != "" {
				next := projection.CodexCitationNext
				if next == 0 {
					next = 1
				}
				cursor := stableCodexTextCursor{Thread: *projection.CodexThread, NativeTurn: *projection.CodexTurn, MessageItem: projection.CodexMessageItem, Citations: projection.CodexCitations, Numbers: projection.CodexCitationNumbers, Buffer: projection.CodexCitationBuffer, Next: next}
				projection.CodexTextCursors[turn] = cursor
				projection.CodexTextCursorChanges[turn] = &cursor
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
				if err := projectGoal(codex.goal); err != nil {
					return columns, nil, err
				}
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
			if codex.collaboration != nil {
				rows, err := codexSubagentWork(codex.collaboration, nowMillis)
				if err != nil {
					return columns, nil, err
				}
				for _, row := range rows {
					emit("backgroundWork", row, true)
				}
			}
			if codex.kind == "activity" {
				projection.PendingReasoningNewlines = 0
				if !stopped {
					if err := saveActiveReasoningPending(turn, turnID, 0); err != nil {
						return columns, nil, err
					}
				}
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
		if jsonString(body["kind"]) == "turnDelta" && stableACPProvider(columns.Provider) && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{")) {
			fields, err := strictFields(body["delta"], "sessionUpdate", "used", "max", "limit", "size", "contextWindow", "context_window", "availableCommands", "title", "currentModeId", "configOptions", "_meta")
			if err != nil {
				return columns, nil, err
			}
			switch jsonString(fields["sessionUpdate"]) {
			case "plan":
				if projection == nil || turnID == "" {
					return columns, nil, errors.New("stable plan requires an active turn")
				}
				projection.PendingReasoningNewlines = 0
				if !stopped {
					if err := saveActiveReasoningPending(turn, turnID, 0); err != nil {
						return columns, nil, err
					}
				} else {
					continue
				}
				id, err := newMessageID()
				if err != nil {
					return columns, nil, err
				}
				id, err = wireuuid.Normalize(id)
				if err != nil {
					return columns, nil, err
				}
				emit("activity", map[string]any{"id": "acp-plan", "kind": "plan", "title": "Plan updated", "detail": nil, "complete": false}, true)
				if len(messages) > 0 {
					messages[len(messages)-1]["streaming"] = json.RawMessage("false")
				}
				activity := map[string]any{"id": id, "source_id": "acp-plan", "kind": "plan", "title": "Plan updated", "detail": nil, "failed": false, "complete": false}
				blocks, err = projectStableActivity(blocks, len(messages), turnID, activity)
				if err != nil {
					return columns, nil, err
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			case "session_info_update":
				if turnID != "" && fields["_meta"] != nil && projection != nil && projection.RuntimeTurnProducts[turn] == turnID {
					switch columns.Provider {
					case "muse":
						err = recordMuseCursor(candidate, fields["_meta"])
					case "amp":
						err = recordAmpThread(candidate, fields["_meta"])
					case "claude":
						err = recordClaudeCheckpoint(candidate, turns[len(turns)-1], fields["_meta"])
					case "pi", "ohMyPi":
						err = recordPiSession(candidate, columns.Provider, fields["_meta"])
					}
					if err != nil {
						return columns, nil, err
					}
				}
				raw, exists := fields["title"]
				if !exists {
					continue
				}
				var title *string
				if err := json.Unmarshal(raw, &title); err != nil {
					return columns, nil, errors.New("invalid ACP session title")
				}
				if title != nil {
					clean := strings.TrimSpace(stripInjectedPromptBlocks(*title))
					if clean == "" || strings.EqualFold(clean, "untitled") {
						continue
					}
				}
				emit("autoTitleUpdated", title, true)
				var prompt bool
				_ = json.Unmarshal(candidate["auto_title_is_prompt"], &prompt)
				display := "New task"
				if columns.AutoTitle != nil && strings.TrimSpace(*columns.AutoTitle) != "" {
					display = *columns.AutoTitle
				}
				if (columns.Title == "New task" || strings.TrimSpace(columns.Title) == "") && (display == "New task" || prompt) && title != nil {
					clean := stripInjectedPromptBlocks(*title)
					if clean != "" && clean != "New task" {
						columns.AutoTitle = &clean
						candidate["auto_title"], _ = json.Marshal(clean)
						delete(candidate, "auto_title_is_prompt")
					}
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
			case "current_mode_update":
				var mode string
				if len(fields["currentModeId"]) == 0 || bytes.Equal(bytes.TrimSpace(fields["currentModeId"]), []byte("null")) || json.Unmarshal(fields["currentModeId"], &mode) != nil {
					return columns, nil, errors.New("invalid ACP mode update")
				}
				continue
			case "config_option_update":
				var options []json.RawMessage
				if len(fields["configOptions"]) == 0 || bytes.Equal(bytes.TrimSpace(fields["configOptions"]), []byte("null")) || json.Unmarshal(fields["configOptions"], &options) != nil {
					return columns, nil, errors.New("invalid ACP configuration update")
				}
				continue
			case "user_message_chunk":
				// ACP echoes the prompt; Goddard already recorded it at submission.
				continue
			case "usage_update":
				positive := func(raw json.RawMessage) *uint64 {
					var n uint64
					if len(raw) == 0 || json.Unmarshal(raw, &n) != nil || n == 0 {
						return nil
					}
					return &n
				}
				tokens := positive(fields["used"])
				var window *uint64
				for _, key := range []string{"max", "limit", "size", "contextWindow", "context_window"} {
					var n uint64
					if len(fields[key]) > 0 && json.Unmarshal(fields[key], &n) == nil && !bytes.Equal(bytes.TrimSpace(fields[key]), []byte("null")) {
						if n > 0 {
							window = &n
						}
						break
					}
				}
				if tokens == nil && window == nil {
					continue
				}
				usage := map[string]json.RawMessage{"tokens": json.RawMessage("0")}
				if raw := bytes.TrimSpace(candidate["context_usage"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
					if json.Unmarshal(raw, &usage) != nil || usage == nil {
						return columns, nil, errors.New("invalid stored context usage")
					}
				}
				if tokens != nil {
					usage["tokens"], _ = json.Marshal(*tokens)
				}
				if window != nil {
					usage["window"], _ = json.Marshal(*window)
				}
				candidate["context_usage"], _ = json.Marshal(usage)
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				emit("usageUpdated", map[string]any{"contextTokens": tokens, "contextWindow": window}, true)
				continue
			case "available_commands_update":
				var list []json.RawMessage
				_ = json.Unmarshal(fields["availableCommands"], &list)
				commands := []map[string]string{}
				for _, raw := range list {
					entry, err := strictFields(raw, "name", "description")
					if err != nil {
						continue
					}
					var name, description string
					if len(entry["name"]) == 0 || json.Unmarshal(entry["name"], &name) != nil || bytes.Equal(bytes.TrimSpace(entry["name"]), []byte("null")) {
						continue
					}
					_ = json.Unmarshal(entry["description"], &description)
					commands = append(commands, map[string]string{"name": name, "description": description})
				}
				if len(commands) != 0 {
					candidate["available_commands"], _ = json.Marshal(commands)
					columns.UpdatedAt = nowSeconds
					candidate["updated_at"], _ = json.Marshal(nowSeconds)
					emit("availableCommands", commands, true)
				}
				continue
			}
		}
		if jsonString(body["kind"]) == "turnDelta" && stableACPProvider(columns.Provider) && bytes.HasPrefix(bytes.TrimSpace(body["delta"]), []byte("{")) {
			if projection == nil {
				return columns, nil, errors.New("stable activity requires attachment state")
			}
			activities, handled, err := stableACPTool(body["delta"], blocks, turnID, projection.ACPState)
			if err != nil {
				return columns, nil, err
			}
			if handled {
				if projection != nil {
					projection.ACPStateChanged = true
				}
				if projection == nil {
					return columns, nil, errors.New("stable activity requires attachment state")
				}
				projection.PendingReasoningNewlines = 0
				if !stopped {
					if err := saveActiveReasoningPending(turn, turnID, 0); err != nil {
						return columns, nil, err
					}
				}
				if stopped {
					continue
				}
				if turnID == "" {
					return columns, nil, errors.New("stable activity requires an active turn")
				}
				for _, activity := range activities {
					id, err := newMessageID()
					if err != nil {
						return columns, nil, err
					}
					id, err = wireuuid.Normalize(id)
					if err != nil {
						return columns, nil, err
					}
					activity["id"] = id
					emit("richActivity", activity, true)
					if len(messages) > 0 {
						messages[len(messages)-1]["streaming"] = json.RawMessage("false")
					}
					blocks, err = projectStableActivity(blocks, len(messages), turnID, activity)
					if err != nil {
						return columns, nil, err
					}
				}
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
				continue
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
			if columns.Provider == "codex" {
				if projection != nil {
					projection.CodexThread = thread
				}
				if thread != nil && *thread != "" && stablePersistentCodex(body["effective"]) {
					candidate["provider_cursor"], _ = json.Marshal(map[string]string{"provider": "codex", "threadId": *thread})
				}
			}
			previous := decodeActivation(string(candidate["config_activation"]))
			if previous == nil || *generation > previous.Generation || (*generation == previous.Generation && *revision > previous.Revision) {
				if (genericACPProvider(columns.Provider) || oneOf(columns.Provider, "muse", "openCode", "deepSeek", "copilot", "claude")) && provider != nil && *provider == columns.Provider && *revision == 0 {
					if err := activateNativeCursor(columns.Provider, candidate, body["effective"]); err != nil {
						return columns, nil, err
					}
				}
				activation, _ := json.Marshal(configActivation{Generation: *generation, Revision: *revision})
				candidate["config_activation"] = activation
				encoded := string(activation)
				columns.ConfigActivation = &encoded
				columns.UpdatedAt = nowSeconds
				candidate["updated_at"], _ = json.Marshal(nowSeconds)
			}
			if columns.Provider == "claude" && model != nil {
				catalogID := strings.TrimSuffix(*model, "[1m]")
				model = &catalogID
			}
			emit("configActivated", map[string]any{"generation": *generation, "revision": *revision, "boundary": boundary, "provider": provider, "model": model, "reasoningEffort": effort}, true)
			// Keep transport negotiation private to the daemon. It is only actionable
			// once this activation page has committed.
			if emitted != nil && *revision == 0 && provider != nil && *provider == columns.Provider && genericACPProvider(*provider) {
				var config struct {
					Options struct {
						Supported *bool `json:"httpMcpSupported"`
					}
				}
				if json.Unmarshal(body["effective"], &config) == nil && config.Options.Supported != nil {
					(*emitted)[len(*emitted)-1].httpMCP = &httpMCPObservation{*provider, *config.Options.Supported}
				}
			}
		case "requestOpened":
			if projection != nil {
				ignored, err := ignoredStableRequest(raw, projection.IgnoredRuntimeTurns)
				if err != nil {
					return columns, nil, err
				}
				if ignored {
					continue
				}
				ignored, err = ignoredStableRequest(raw, projection.SettledRuntimeTurns)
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
			if projection != nil && seq > 0 {
				if through, ok := projection.UnsettledAnswers[*id]; ok && seq > through {
					delete(projection.UnsettledAnswers, *id)
				}
			}
			if projection != nil && seq > 0 && seq <= projection.RequestThrough && !projection.UnansweredRequests[*id] {
				continue
			}
			if projection != nil {
				if warning, ok := projection.AutoResolvedRequests[*id]; ok {
					if warning != nil && emitted != nil {
						body, _ := json.Marshal(warning.Error())
						*emitted = append(*emitted, StableDriverEvent{Kind: "error", Payload: body, Replayable: true})
					}
					continue
				}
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
			if projection != nil {
				var seq uint64
				if len(fields["sequence"]) > 0 && json.Unmarshal(fields["sequence"], &seq) != nil {
					return columns, nil, errors.New("invalid runtime request sequence")
				}
				if through, ok := projection.UnsettledAnswers[*id]; ok && seq > through {
					delete(projection.UnsettledAnswers, *id)
				}
			}
			emit("requestSettled", map[string]any{"requestId": *id}, true)
		case "turnStarted":
			if projection != nil {
				clearReasoningPending(turn)
				projection.PendingReasoningNewlines = 0
				projection.ActiveReasoningTurn = turn
			}
			if stopped {
				continue
			}
			if columns.ArchivedAt != nil {
				return columns, nil, errors.New("cannot start an archived session")
			}
			_, handoff, err := pendingPromptContext(candidate)
			if err != nil {
				return columns, nil, err
			}
			if oneOf(columns.Provider, "cursor", "amp") {
				// A failed dispatch must leave branch history intact for retry.
				cursor, history, err := providerForkContext(columns.Provider, candidate["provider_cursor"])
				if err != nil {
					return columns, nil, err
				}
				if history != "" {
					delete(cursor, "forkContext")
					candidate["provider_cursor"], _ = json.Marshal(cursor)
				}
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
				turns = append(turns, newProductTurn(turnID, len(turns)+1, nowSeconds))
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
			if projection != nil && projection.RuntimeTurnProducts != nil {
				runtimeTurn, err := wireuuid.Normalize(jsonString(body["turnId"]))
				if err != nil {
					return columns, nil, errors.New("invalid runtime started turn identity")
				}
				productTurn, err := wireuuid.Normalize(turnID)
				if err != nil {
					return columns, nil, errors.New("invalid product turn identity")
				}
				if previous := projection.RuntimeTurnProducts[runtimeTurn]; previous != "" && previous != productTurn {
					return columns, nil, errors.New("runtime turn belongs to another product turn")
				}
				if projection.RuntimeTurnProducts[runtimeTurn] == "" {
					for other, product := range projection.RuntimeTurnProducts {
						if other != runtimeTurn && product == productTurn && !projection.SettledRuntimeTurns[other] {
							return columns, nil, errors.New("multiple open runtime turns cannot share a product turn")
						}
					}
					projection.RuntimeTurnProducts[runtimeTurn] = productTurn
					projection.NewRuntimeTurnProducts[runtimeTurn] = productTurn
				}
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
				if projection != nil && codex.kind == "reasoning" && !stopped && turnID != "" && projection.RuntimeTurnProducts[turn] == turnID && projection.CodexThread != nil && projection.CodexTurn != nil && projection.CodexReasoningItem != nil && *projection.CodexThread != "" && *projection.CodexTurn != "" && *projection.CodexReasoningItem != "" {
					cursor := stableCodexReasoningCursor{Thread: *projection.CodexThread, NativeTurn: *projection.CodexTurn, Item: *projection.CodexReasoningItem, Index: projection.CodexReasoningIndex}
					projection.CodexReasoningCursors[turn] = cursor
					projection.CodexReasoningCursorChanges[turn] = cursor
				}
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
					if !stopped {
						if err := saveActiveReasoningPending(turn, turnID, projection.PendingReasoningNewlines); err != nil {
							return columns, nil, err
						}
					}
					emit("reasoningDelta", "", false)
					continue
				}
				if projection.PendingReasoningNewlines >= 2 {
					thought = "\n\n" + thought
				}
				projection.PendingReasoningNewlines = 0
				if !stopped {
					if err := saveActiveReasoningPending(turn, turnID, 0); err != nil {
						return columns, nil, err
					}
				}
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
			if stopped {
				continue
			}
			delta, shouldEmit, err := stableTextDelta(columns.Provider, body["delta"])
			if err != nil {
				return columns, nil, err
			}
			if !shouldEmit {
				continue
			}
			if turnID == "" {
				return columns, nil, errors.New("stable text projection requires an active turn")
			}
			if projection != nil {
				projection.PendingReasoningNewlines = 0
				if err := saveActiveReasoningPending(turn, turnID, 0); err != nil {
					return columns, nil, err
				}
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
				if cursor, ok := projection.CodexTextCursors[turn]; ok && cursor.Buffer != "" {
					cursor.Buffer = ""
					projection.CodexTextCursors[turn] = cursor
					projection.CodexTextCursorChanges[turn] = &cursor
					projection.CodexTextCursorObserved[turn] = true
				}
				clearReasoningPending(turn)
				projection.PendingReasoningNewlines = 0
				projection.ActiveReasoningTurn = ""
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
					if oneOf(columns.Provider, "kimi", "grok", "claude", "amp", "pi", "ohMyPi", "copilot", "deepSeek", "openCode", "muse") && result["status"] == "failed" {
						detail, ok := result["nativeFailure"].(string)
						if !ok || detail == "" {
							return columns, nil, errors.New("missing native turn failure")
						}
						if err := projectFailure(detail, false); err != nil {
							return columns, nil, err
						}
						success = false
					} else if turn, ok := result["turn"].(map[string]any); ok {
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
	flushHistorical()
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

// stableTextDelta implements the ACP agent-message chunk path used by the stable host.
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
	if !stableACPProvider(provider) {
		return "", false, errors.New("native runtime delta is not yet supported")
	}
	fields, err := strictFields(trimmed, "sessionUpdate", "content")
	if err != nil || jsonString(fields["sessionUpdate"]) != "agent_message_chunk" {
		return "", false, errors.New("native runtime delta is not yet supported")
	}
	text, err = stableACPContent(fields["content"])
	if err != nil {
		return "", false, err
	}
	return text, text != "", nil
}

// stableACPContent accepts the content blocks the typed ACP host can emit.
// Rust projects only top-level text; other valid blocks produce no event.
func stableACPContent(raw json.RawMessage) (string, error) {
	fields, err := strictFields(raw, "type", "text", "data", "mimeType", "name", "uri", "resource")
	if err != nil {
		return "", errors.New("invalid ACP content block")
	}
	stringField := func(fields map[string]json.RawMessage, key string) (string, bool) {
		var value string
		raw := bytes.TrimSpace(fields[key])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &value) != nil {
			return "", false
		}
		return value, true
	}
	required := func(fields map[string]json.RawMessage, keys ...string) bool {
		for _, key := range keys {
			if _, ok := stringField(fields, key); !ok {
				return false
			}
		}
		return true
	}
	switch jsonString(fields["type"]) {
	case "text":
		if text, ok := stringField(fields, "text"); ok {
			return text, nil
		}
	case "image", "audio":
		if required(fields, "data", "mimeType") {
			return "", nil
		}
	case "resource_link":
		if required(fields, "name", "uri") {
			return "", nil
		}
	case "resource":
		resource, err := strictFields(fields["resource"], "uri", "text", "blob")
		if err == nil && required(resource, "uri") && (required(resource, "text") || required(resource, "blob")) {
			return "", nil
		}
	}
	return "", errors.New("invalid ACP content block")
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
	if !stableACPProvider(provider) || len(trimmed) == 0 || trimmed[0] != '{' {
		return "", false, nil
	}
	fields, err := strictFields(trimmed, "sessionUpdate", "content")
	if err != nil {
		return "", false, err
	}
	if jsonString(fields["sessionUpdate"]) != "agent_thought_chunk" {
		return "", false, nil
	}
	text, err := stableACPContent(fields["content"])
	return text, true, err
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
