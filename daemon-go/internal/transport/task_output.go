package transport

import (
	"bytes"
	"encoding/json"
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

const maxBackgroundItems = 32
const maxBackgroundOutputBytes = 64 * 1024

type backgroundKey struct {
	Kind       string `json:"kind"`
	ProviderID string `json:"providerId"`
}
type backgroundItem struct {
	key              backgroundKey
	fields           map[string]json.RawMessage
	started, updated uint64
	status           string
}
type taskOutput struct {
	items map[backgroundKey]*backgroundItem
}

func validOptionalBackgroundField[T any](fields map[string]json.RawMessage, name string) bool {
	raw, ok := fields[name]
	if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return true
	}
	var value T
	return json.Unmarshal(raw, &value) == nil
}

func validOptionalTranslation(fields map[string]json.RawMessage, name string) bool {
	raw, ok := fields[name]
	if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return true
	}
	var translation map[string]json.RawMessage
	if json.Unmarshal(raw, &translation) != nil || translation == nil {
		return false
	}
	if _, err := stringField(translation, "key"); err != nil {
		return false
	}
	if raw, ok := translation["args"]; ok {
		var args map[string]json.RawMessage
		if json.Unmarshal(raw, &args) != nil || args == nil {
			return false
		}
		for key := range args {
			if _, err := stringField(args, key); err != nil {
				return false
			}
		}
	}
	return true
}

func decodeBackgroundItem(raw json.RawMessage) *backgroundItem {
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil || fields == nil {
		return nil
	}
	key, ok := decodeBackgroundKey(fields["key"])
	if !ok {
		return nil
	}
	if _, err := stringField(fields, "title"); err != nil {
		return nil
	}
	status, err := stringField(fields, "status")
	if err != nil || !validBackgroundStatus(status) {
		return nil
	}
	started, err := numberField[uint64](fields, "startedAtMs")
	if err != nil {
		return nil
	}
	updated, err := numberField[uint64](fields, "updatedAtMs")
	if err != nil {
		return nil
	}
	for _, field := range []string{"outputTruncated", "background", "canStop"} {
		var value bool
		raw, ok := fields[field]
		if !ok || string(raw) == "null" || json.Unmarshal(raw, &value) != nil {
			return nil
		}
	}
	for _, field := range []string{"detail", "command", "cwd", "output", "controlId", "originActivityId", "role", "model", "parentId"} {
		if !validOptionalBackgroundField[string](fields, field) {
			return nil
		}
	}
	if !validOptionalBackgroundField[uint64](fields, "durationMs") || !validOptionalBackgroundField[int32](fields, "exitCode") || !validOptionalTranslation(fields, "titleI18n") {
		return nil
	}
	return &backgroundItem{key: key, fields: fields, started: started, updated: updated, status: status}
}
func decodeBackgroundKey(raw json.RawMessage) (backgroundKey, bool) {
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil {
		return backgroundKey{}, false
	}
	kind, e1 := stringField(fields, "kind")
	id, e2 := stringField(fields, "providerId")
	key := backgroundKey{Kind: kind, ProviderID: id}
	return key, e1 == nil && e2 == nil && validBackgroundKey(key)
}
func validBackgroundKey(key backgroundKey) bool {
	return key.Kind == "process" || key.Kind == "monitor" || key.Kind == "subagent"
}
func validBackgroundStatus(status string) bool {
	switch status {
	case "starting", "running", "monitoring", "stopping", "completed", "failed", "stopped", "lost":
		return true
	}
	return false
}
func liveBackground(status string) bool {
	return status == "starting" || status == "running" || status == "monitoring" || status == "stopping"
}
func (item *backgroundItem) set(key string, value any) {
	encoded, _ := json.Marshal(value)
	item.fields[key] = encoded
}
func (item *backgroundItem) boundOutput() {
	var output string
	if json.Unmarshal(item.fields["output"], &output) != nil {
		return
	}
	if len(output) > maxBackgroundOutputBytes {
		start := len(output) - maxBackgroundOutputBytes/2
		for start < len(output) && !utf8.RuneStart(output[start]) {
			start++
		}
		item.set("output", output[start:])
		item.set("outputTruncated", true)
	}
}
func (o *taskOutput) upsert(item *backgroundItem) {
	if o.items == nil {
		o.items = make(map[backgroundKey]*backgroundItem)
	}
	if old := o.items[item.key]; old != nil && (len(item.fields["output"]) == 0 || string(item.fields["output"]) == "null") {
		if raw, ok := old.fields["output"]; ok {
			item.fields["output"] = append(json.RawMessage(nil), raw...)
		}
		var before, after bool
		_ = json.Unmarshal(old.fields["outputTruncated"], &before)
		_ = json.Unmarshal(item.fields["outputTruncated"], &after)
		item.set("outputTruncated", before || after)
	}
	item.boundOutput()
	if o.items[item.key] == nil && len(o.items) == maxBackgroundItems {
		var oldest *backgroundItem
		for _, candidate := range o.items {
			if oldest == nil || candidate.updated < oldest.updated {
				oldest = candidate
			}
		}
		delete(o.items, oldest.key)
	}
	o.items[item.key] = item
}
func (o *taskOutput) apply(event DriverEvent) {
	if event.Kind != "backgroundWork" {
		return
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(event.Payload, &fields) != nil {
		return
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return
	}
	switch kind {
	case "upsert":
		if item := decodeBackgroundItem(event.Payload); item != nil {
			delete(item.fields, "type")
			o.upsert(item)
		}
	case "reconcileProcesses", "reconcileLive":
		var rawItems []json.RawMessage
		if json.Unmarshal(fields["items"], &rawItems) != nil || rawItems == nil {
			return
		}
		items := make([]*backgroundItem, 0, len(rawItems))
		for _, raw := range rawItems {
			item := decodeBackgroundItem(raw)
			if item == nil {
				return
			}
			items = append(items, item)
		}
		for key, old := range o.items {
			if !liveBackground(old.status) || (kind == "reconcileProcesses" && key.Kind != "process") {
				continue
			}
			found := false
			for _, item := range items {
				if item.key == key {
					found = true
					break
				}
			}
			if !found {
				old.status = "lost"
				old.set("status", "lost")
				old.set("canStop", false)
			}
		}
		for _, item := range items {
			o.upsert(item)
		}
	case "outputDelta":
		key, ok := decodeBackgroundKey(fields["key"])
		delta, err := stringField(fields, "delta")
		if !ok || err != nil {
			return
		}
		if item := o.items[key]; item != nil {
			var output string
			_ = json.Unmarshal(item.fields["output"], &output)
			item.set("output", output+delta)
			item.boundOutput()
		}
	case "stopRequested":
		key, ok := decodeBackgroundKey(event.Payload)
		if !ok {
			return
		}
		if item := o.items[key]; item != nil {
			item.status = "stopping"
			item.set("status", "stopping")
		}
	case "stopFailed":
		key, ok := decodeBackgroundKey(fields["key"])
		message, err := stringField(fields, "message")
		if !ok || err != nil || !validOptionalTranslation(fields, "message_i18n") {
			return
		}
		if item := o.items[key]; item != nil && liveBackground(item.status) {
			if key.Kind == "monitor" {
				item.status = "monitoring"
			} else {
				item.status = "running"
			}
			item.set("status", item.status)
			var translation *struct {
				Key  string            `json:"key"`
				Args map[string]string `json:"args"`
			}
			if raw := fields["message_i18n"]; len(raw) != 0 && json.Unmarshal(raw, &translation) == nil && translation != nil {
				message = localization.Render(translation.Key, translation.Args)
			}
			item.set("detail", message)
		}
	}
}
func (o *taskOutput) snapshot() []DriverEvent {
	items := make([]*backgroundItem, 0, len(o.items))
	for _, item := range o.items {
		items = append(items, item)
	}
	sort.SliceStable(items, func(i, j int) bool { return items[i].started < items[j].started })
	result := make([]DriverEvent, 0, len(items))
	for _, item := range items {
		fields := make(map[string]json.RawMessage, len(item.fields)+1)
		for key, value := range item.fields {
			fields[key] = value
		}
		fields["type"] = json.RawMessage(`"upsert"`)
		payload, err := json.Marshal(fields)
		if err == nil {
			result = append(result, DriverEvent{Kind: "backgroundWork", Payload: payload})
		}
	}
	return result
}

// RestoreTaskOutput sends retained process state to one subscriber without replaying it.
func (h *Hub) RestoreTaskOutput(session, runtime string, target *Subscription) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if output := h.taskOutput[session]; output != nil {
		for _, event := range output.snapshot() {
			if !h.emitToLocked(session, runtime, event, target) {
				return
			}
		}
	}
}

// RestoreRecoveryState queues the cached attention and background state as one
// ordered handoff. It does not establish that either cache is authoritative.
func (h *Hub) RestoreRecoveryState(session, runtime string, generation uint64, target *Subscription) bool {
	return h.restoreRecoveryState(session, runtime, generation, target, nil, false)
}

// RestoreRecoveryStateMatchingProviders refuses completion when the hub's
// provider cards differ from the current host snapshot. A nil slice still
// represents an authoritative empty provider snapshot.
func (h *Hub) RestoreRecoveryStateMatchingProviders(session, runtime string, generation uint64, target *Subscription, providers []DriverEvent, reset bool) bool {
	return h.restoreRecoveryState(session, runtime, generation, target, &providers, reset)
}

func (h *Hub) restoreRecoveryState(session, runtime string, generation uint64, target *Subscription, providers *[]DriverEvent, reset bool) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.currentRecoveryLocked(session, runtime, generation, target) {
		return false
	}
	if reset && !h.subscribers[target.id].views[session].ProviderReset {
		return false
	}
	if providers != nil && !h.attention[session].matchesProvider(*providers) {
		return false
	}
	if reset {
		if providers == nil {
			return false
		}
		var permission, question json.RawMessage
		for _, event := range *providers {
			if _, ok := requestID(event); !ok {
				return false
			}
			switch event.Kind {
			case "permission":
				permission = event.Payload
			case "userInputRequested":
				question = event.Payload
			default:
				return false
			}
		}
		payload, err := json.Marshal(map[string]any{"viewGeneration": generation, "permission": permission, "question": question})
		if err != nil || !h.emitToLocked(session, runtime, DriverEvent{Kind: "taskViewProviderReset", Payload: payload}, target) {
			return false
		}
	}
	if attention := h.attention[session]; attention != nil {
		for _, event := range attention.snapshot() {
			if reset {
				id, ok := requestID(event)
				if !ok {
					return false
				}
				if event.Kind == "permission" && !isDaemonRequest(id) || event.Kind == "userInputRequested" && !strings.HasPrefix(id, "agent-ask-") {
					continue // Provider cards are part of the fenced reset.
				}
			}
			if !h.emitToLocked(session, runtime, event, target) {
				return false
			}
		}
	}
	if output := h.taskOutput[session]; output != nil {
		for _, event := range output.snapshot() {
			if !h.emitToLocked(session, runtime, event, target) {
				return false
			}
		}
	}
	return true
}

// CompleteRecovery delivers the completion only while the same recovery view
// is still active. A newer view must not be completed by an older request.
func (h *Hub) CompleteRecovery(session, runtime string, generation uint64, target *Subscription, event DriverEvent) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.currentRecoveryLocked(session, runtime, generation, target) {
		return false
	}
	return h.emitToLocked(session, runtime, event, target)
}

func (h *Hub) currentRecoveryLocked(session, runtime string, generation uint64, target *Subscription) bool {
	active, ok := h.active[session]
	if !ok || active != runtime {
		return false
	}
	sub := h.subscribers[target.id]
	if sub == nil || (sub.filter != "" && sub.filter != session) {
		return false
	}
	view, ok := sub.views[session]
	return ok && view.Generation == generation && view.Detail && view.Recovery
}
