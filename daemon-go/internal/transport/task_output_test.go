package transport

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"
	"unicode/utf8"
)

func TestTaskOutputRestoreAndReconcile(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	viewer, _ := hub.Subscribe(Admission{}, "")
	if !hub.SetTaskView(viewer, "s", TaskViewInterest{Generation: 1}) {
		t.Fatal("hide failed")
	}
	emit := func(payload string) {
		hub.Emit("s", "r", DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(payload)}, false)
	}
	emit(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"shell","status":"running","startedAtMs":1,"updatedAtMs":2,"output":"start","outputTruncated":false,"background":true,"canStop":true}`)
	var metadata map[string]any
	if len(viewer.Messages) != 1 || json.Unmarshal((<-viewer.Messages).Event.Payload, &metadata) != nil || metadata["type"] != "upsert" || metadata["output"] != nil {
		t.Fatal("expected only process metadata")
	}
	delta, _ := json.Marshal(map[string]any{"type": "outputDelta", "key": map[string]string{"kind": "process", "providerId": "p"}, "delta": strings.Repeat("界", 100_000)})
	emit(string(delta))
	if len(viewer.Messages) != 0 {
		t.Fatal("hidden viewer received process output")
	}
	if !hub.SetTaskView(viewer, "s", TaskViewInterest{Generation: 2, Detail: true}) {
		t.Fatal("show failed")
	}
	hub.RestoreTaskOutput("s", "r", viewer)
	if len(viewer.Messages) != 1 {
		t.Fatal("expected one restored process")
	}
	restored := <-viewer.Messages
	var process struct {
		Type, Output    string
		OutputTruncated bool
	}
	if restored.Event.Kind != "backgroundWork" || json.Unmarshal(restored.Event.Payload, &process) != nil || process.Type != "upsert" || !process.OutputTruncated || len(process.Output) > 64*1024 || !utf8.Valid(restored.Event.Payload) || !strings.HasSuffix(process.Output, "界") {
		t.Fatal("expected a bounded UTF-8 process output tail")
	}
	hub.Unsubscribe(viewer)
	emit(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"shell","status":"running","startedAtMs":1,"updatedAtMs":3,"output":null,"outputTruncated":false,"background":true,"canStop":true}`)
	emit(`{"type":"reconcileProcesses","items":[]}`)
	target, _ := hub.Subscribe(Admission{}, "")
	other, _ := hub.Subscribe(Admission{}, "")
	hub.RestoreTaskOutput("s", "r", target)
	var item struct {
		Type, Status, Output     string
		OutputTruncated, CanStop bool
	}
	event := <-target.Messages
	if err := json.Unmarshal(event.Event.Payload, &item); err != nil {
		t.Fatal(err)
	}
	if item.Type != "upsert" || item.Status != "lost" || item.CanStop || !item.OutputTruncated || len(item.Output) > maxBackgroundOutputBytes || !utf8.ValidString(item.Output) || !strings.HasSuffix(item.Output, "界") {
		t.Fatalf("restored item: type=%s status=%s stop=%v truncated=%v bytes=%d", item.Type, item.Status, item.CanStop, item.OutputTruncated, len(item.Output))
	}
	select {
	case e := <-other.Messages:
		t.Fatalf("output leaked: %+v", e)
	default:
	}
	hub.BeginRuntime("s", "new")
	<-target.Messages
	<-other.Messages
	hub.RestoreTaskOutput("s", "new", target)
	select {
	case e := <-target.Messages:
		t.Fatalf("stale output: %+v", e)
	default:
	}
}

func TestTaskOutputCapacityAndStop(t *testing.T) {
	output := taskOutput{}
	for i := 0; i < maxBackgroundItems+1; i++ {
		payload, _ := json.Marshal(map[string]any{"type": "upsert", "key": map[string]any{"kind": "monitor", "providerId": fmt.Sprint(i)}, "title": "m", "status": "monitoring", "startedAtMs": i, "updatedAtMs": i, "output": nil, "outputTruncated": false, "background": true, "canStop": true})
		output.apply(DriverEvent{Kind: "backgroundWork", Payload: payload})
	}
	if len(output.items) != maxBackgroundItems || output.items[backgroundKey{Kind: "monitor", ProviderID: "0"}] != nil {
		t.Fatal("oldest item not evicted")
	}
	output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"stopRequested","kind":"monitor","providerId":"1"}`)})
	output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"stopFailed","key":{"kind":"monitor","providerId":"1"},"message":"failed"}`)})
	item := output.items[backgroundKey{Kind: "monitor", ProviderID: "1"}]
	if item.status != "monitoring" || string(item.fields["detail"]) != `"failed"` {
		t.Fatalf("stop failed: %+v", item)
	}
}

func TestTaskOutputRejectsMalformedRetainedItems(t *testing.T) {
	base := `{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"shell","status":"running","startedAtMs":1,"updatedAtMs":2,"output":"original","outputTruncated":false,"background":true,"canStop":true}`
	for name, value := range map[string]any{
		"detail": 42, "command": false, "cwd": []any{}, "output": 3,
		"controlId": 3, "originActivityId": 3, "role": 3, "model": 3, "parentId": 3,
		"durationMs": -1, "exitCode": 2147483648,
		"titleI18n": map[string]any{"key": "background.process", "args": map[string]any{"name": nil}},
	} {
		t.Run(name, func(t *testing.T) {
			output := taskOutput{}
			output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(base)})
			var item map[string]any
			if err := json.Unmarshal([]byte(base), &item); err != nil {
				t.Fatal(err)
			}
			item[name] = value
			invalid, _ := json.Marshal(item)
			output.apply(DriverEvent{Kind: "backgroundWork", Payload: invalid})
			delete(item, "type")
			reconcile, _ := json.Marshal(map[string]any{"type": "reconcileProcesses", "items": []any{item}})
			output.apply(DriverEvent{Kind: "backgroundWork", Payload: reconcile})
			retained := output.items[backgroundKey{Kind: "process", ProviderID: "p"}]
			if retained == nil || retained.status != "running" || string(retained.fields["output"]) != `"original"` {
				t.Fatalf("malformed event changed retained output: %+v", retained)
			}
		})
	}
}

func TestTaskOutputRejectsMalformedStopTranslation(t *testing.T) {
	output := taskOutput{}
	output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"shell","titleI18n":{"key":"background.process","args":{"name":"shell"}},"status":"stopping","startedAtMs":1,"updatedAtMs":2,"output":null,"outputTruncated":false,"background":true,"canStop":true}`)})
	item := output.items[backgroundKey{Kind: "process", ProviderID: "p"}]
	if item == nil {
		t.Fatal("valid item was rejected")
	}
	output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"stopFailed","key":{"kind":"process","providerId":"p"},"message":"failed","message_i18n":{"key":"error","args":null}}`)})
	if item.status != "stopping" {
		t.Fatal("malformed translation changed the retained status")
	}
	output.apply(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"stopFailed","key":{"kind":"process","providerId":"p"},"message":"fallback","message_i18n":{"key":"background.stop_not_running"}}`)})
	if item.status != "running" || string(item.fields["detail"]) != `"The process is no longer running."` {
		t.Fatal("valid stop failure was not retained")
	}
}
