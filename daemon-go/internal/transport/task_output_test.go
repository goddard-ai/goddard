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
	emit := func(payload string) {
		hub.Emit("s", "r", DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(payload)}, false)
	}
	emit(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"shell","status":"running","startedAtMs":1,"updatedAtMs":2,"output":"start","outputTruncated":false,"background":true,"canStop":true}`)
	delta, _ := json.Marshal(map[string]any{"type": "outputDelta", "key": map[string]string{"kind": "process", "providerId": "p"}, "delta": strings.Repeat("界", 30000)})
	emit(string(delta))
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
