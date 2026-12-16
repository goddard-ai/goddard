package transport

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"
)

type testBackend struct {
	calls int
	fail  bool
	agent string
}

func (b *testBackend) Handle(_ context.Context, _ Request, agent string) (json.RawMessage, error) {
	b.calls++
	b.agent = agent
	if b.fail {
		return nil, errors.New("backend failed")
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
func TestDispatcherScopeAndRetries(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &testBackend{}
	d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	request := Request{RequestID: "same", SessionID: "s", RuntimeID: "r", Command: json.RawMessage(`{"type":"getSettings"}`)}
	result, err := d.Dispatch(context.Background(), request, Admission{Primary: true})
	if err != nil || !result.Executed || !result.Respond || backend.calls != 1 {
		t.Fatalf("first %+v %v", result, err)
	}
	result, err = d.Dispatch(context.Background(), request, Admission{Primary: true})
	if err != nil || result.Executed || backend.calls != 1 {
		t.Fatalf("retry %+v %v", result, err)
	}
	// Agent authorization precedes the global cache, even for an existing ID.
	result, err = d.Dispatch(context.Background(), request, Admission{AgentTask: "agent"})
	if err != nil || result.Executed || !strings.Contains(string(result.Outcome), "agent credential") || backend.calls != 1 {
		t.Fatalf("agent rejection %+v %v", result, err)
	}
	request.RequestID = "agent-id"
	request.Command = json.RawMessage(`{"type":"agentReadSession"}`)
	result, err = d.Dispatch(context.Background(), request, Admission{AgentTask: "agent"})
	if err != nil || !result.Executed || backend.agent != "agent" {
		t.Fatalf("agent allowed %+v %v", result, err)
	}
	request.RequestID = nilRequestID
	request.Command = json.RawMessage(`{"type":"getSettings"}`)
	result, err = d.Dispatch(context.Background(), request, Admission{Primary: true})
	if err != nil || result.Respond || !result.Executed {
		t.Fatalf("notification %+v %v", result, err)
	}
}
func TestDispatcherExposureRequiresPrimaryAndBypassesCache(t *testing.T) {
	hub, _ := NewHub()
	backend := &testBackend{}
	cache := &ResponseCache{}
	d := Dispatcher{Hub: hub, Cache: cache, Backend: backend}
	req := Request{RequestID: "id", Command: json.RawMessage(`{"type":"setDaemonExposure"}`)}
	if err := cache.Store("id", json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)); err != nil {
		t.Fatal(err)
	}
	result, err := d.Dispatch(context.Background(), req, Admission{})
	if err != nil || result.Executed || !strings.Contains(string(result.Outcome), "primary authentication token") {
		t.Fatalf("paired: %+v %v", result, err)
	}
	result, err = d.Dispatch(context.Background(), req, Admission{Primary: true})
	if err != nil || !result.Executed || backend.calls != 1 {
		t.Fatalf("primary: %+v %v", result, err)
	}
}
func TestDispatcherRuntimeAndAttention(t *testing.T) {
	hub, _ := NewHub()
	backend := &testBackend{fail: true}
	d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	request := Request{RequestID: "start", SessionID: "s", RuntimeID: "r", Command: json.RawMessage(`{"type":"start"}`)}
	result, err := d.Dispatch(context.Background(), request, Admission{Primary: true})
	if err != nil || !strings.Contains(string(result.Outcome), "backend failed") {
		t.Fatalf("start: %+v %v", result, err)
	}
	if _, active := hub.active["s"]; active {
		t.Fatal("failed start retained runtime")
	}
	hub.BeginRuntime("s", "r")
	hub.Emit("s", "r", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"permit"}`)}, true)
	backend.fail = false
	request.RequestID = "resolve"
	request.Command = json.RawMessage(`{"type":"respond","requestId":"permit"}`)
	result, err = d.Dispatch(context.Background(), request, Admission{Primary: true})
	if err != nil || !result.Executed {
		t.Fatalf("response: %+v %v", result, err)
	}
	sub, _ := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r", Epoch: hub.epoch, Sequence: 999}}}, "")
	hub.RestoreAttention("s", "r", sub)
	select {
	case event := <-sub.Messages:
		t.Fatalf("permission remained: %+v", event)
	default:
	}
}

func TestAgentCommandAllowlist(t *testing.T) {
	for _, kind := range []string{"boss", "agentCreateSession", "agentPrompt", "agentWireframe", "wireframeComments", "agentRenameSelf", "agentScratch", "agentProposeArchive", "agentMergeSubmit", "agentReadSession", "agentSearchSessions", "agentHistorySearch", "agentProjectMap", "agentAsk", "agentResources", "agentListModels", "agentComputerUse", "agentComputerUseRun", "agentComputerUseReset", "upsertCustomCommand", "removeCustomCommand", "listCustomCommands"} {
		if !isAgentCommand(kind) {
			t.Errorf("missing %s", kind)
		}
	}
	for _, kind := range []string{"getSettings", "start", "setDaemonExposure", "agentUnknown", "AgentPrompt"} {
		if isAgentCommand(kind) {
			t.Errorf("unexpected %s", kind)
		}
	}
}
