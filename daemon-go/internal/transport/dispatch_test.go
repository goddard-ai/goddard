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

type malformedAgentBackend struct{}

type replacedAttentionBackend struct {
	hub     *Hub
	runtime string
}

func (b replacedAttentionBackend) Handle(_ context.Context, request Request, _ string) (json.RawMessage, error) {
	if b.runtime != request.RuntimeID {
		b.hub.BeginRuntime(request.SessionID, b.runtime)
	}
	b.hub.Emit(request.SessionID, b.runtime, DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"permit","title":"new"}`)}, true)
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func (malformedAgentBackend) Handle(context.Context, Request, string) (json.RawMessage, error) {
	return json.RawMessage(`{"status":"ok"}`), nil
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
	// Even a credential request reusing a cached primary request ID must be
	// rejected before the backend or cached response can reveal anything.
	request.Command = json.RawMessage(`{"type":"getInferenceCredential","provider":"vercelGateway"}`)
	result, err = d.Dispatch(context.Background(), request, Admission{AgentTask: "agent"})
	if err != nil || result.Executed || !result.Respond || !strings.Contains(string(result.Outcome), "agent credential") || backend.calls != 1 {
		t.Fatalf("scoped credential request was not rejected before dispatch")
	}
	request.RequestID = "agent-id"
	request.Command = json.RawMessage(`{"type":"agentReadSession"}`)
	result, err = d.Dispatch(context.Background(), request, Admission{AgentTask: "agent"})
	if err != nil || !result.Executed || backend.agent != "agent" {
		t.Fatalf("agent allowed %+v %v", result, err)
	}
}

func TestDispatcherNotificationExecutesWithoutReplyOrCache(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &testBackend{}
	d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	request := Request{RequestID: nilRequestID, SessionID: nilRequestID, RuntimeID: nilRequestID, Command: json.RawMessage(`{"type":"getSettings"}`)}
	for attempt := 1; attempt <= 2; attempt++ {
		result, err := d.Dispatch(context.Background(), request, Admission{Primary: true})
		if err != nil || result.Respond || !result.Executed || backend.calls != attempt {
			t.Fatalf("notification %d: %+v %v, calls %d", attempt, result, err, backend.calls)
		}
		var outcome struct{ Status string }
		if json.Unmarshal(result.Outcome, &outcome) != nil || outcome.Status != "ok" {
			t.Fatalf("unexpected outcome %s", result.Outcome)
		}
		if _, ok := d.Cache.Lookup(nilRequestID); ok || d.Cache.count != 0 {
			t.Fatal("notification cached")
		}
	}
}

func TestAgentIngressAuthorizesBeforeBackendAndReturnsPayload(t *testing.T) {
	backend := &testBackend{}
	const task = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	const request = "10000000-0000-4000-8000-000000000003"
	cancelled, cancel := context.WithCancel(context.Background())
	cancel()
	if result := ExecuteDeferredAgentIngress(cancelled, backend, task, runtime, request, json.RawMessage(`{"type":"agentAsk"}`)); !strings.Contains(string(result), `"outcome":"uncertain"`) || backend.calls != 0 {
		t.Fatalf("cancelled deferred request executed: %s", result)
	}
	for _, subject := range []string{`{"type":"getSettings"}`, `{"type":"getInferenceCredential","provider":"vercelGateway"}`, `{"type":"start","type":"agentScratch"}`, `null`} {
		result := ExecuteAgentIngress(context.Background(), backend, task, runtime, request, json.RawMessage(subject))
		if !strings.Contains(string(result), `"outcome":"failed"`) || backend.calls != 0 {
			t.Fatalf("unauthorized command: %s", result)
		}
	}
	result := ExecuteAgentIngress(context.Background(), backend, task, runtime, request, json.RawMessage(`{"type":"agentScratch"}`))
	if string(result) != `{"outcome":"completed","result":{"type":"ack"}}` || backend.calls != 1 || backend.agent != task {
		t.Fatalf("agent result: %s", result)
	}
	backend.fail = true
	result = ExecuteAgentIngress(context.Background(), backend, task, runtime, request, json.RawMessage(`{"type":"agentScratch"}`))
	if !strings.Contains(string(result), `"outcome":"failed"`) || !strings.Contains(string(result), "backend failed") {
		t.Fatalf("agent failure: %s", result)
	}
	result = ExecuteAgentIngress(context.Background(), malformedAgentBackend{}, task, runtime, request, json.RawMessage(`{"type":"agentScratch"}`))
	if !strings.Contains(string(result), `"outcome":"uncertain"`) {
		t.Fatalf("invalid post-execution response was treated as definite: %s", result)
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

func TestAnswerDoesNotClearAReplacedAttention(t *testing.T) {
	for _, runtime := range []string{"old", "new"} {
		t.Run(runtime, func(t *testing.T) {
			hub, err := NewHub()
			if err != nil {
				t.Fatal(err)
			}
			hub.BeginRuntime("s", "old")
			hub.Emit("s", "old", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"permit","title":"old"}`)}, true)
			d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: replacedAttentionBackend{hub: hub, runtime: runtime}}
			request := Request{RequestID: "answer", SessionID: "s", RuntimeID: "old", Command: json.RawMessage(`{"type":"respond","requestId":"permit"}`)}
			if _, err := d.Dispatch(context.Background(), request, Admission{Primary: true}); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: runtime, Epoch: hub.epoch, Sequence: 999}}}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			hub.RestoreAttention("s", runtime, sub)
			if event := nextReplay(t, sub); event.Event.Kind != "permission" || !strings.Contains(string(event.Event.Payload), `"title":"new"`) {
				t.Fatalf("new request was cleared by an earlier answer: %+v", event)
			}
		})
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

func TestTaskStateMutationNotifiesOtherClientsOnce(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	source, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(source)
	observer, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(observer)
	feed, err := hub.Subscribe(Admission{}, "session")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(feed)
	backend := &testBackend{}
	d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	req := Request{RequestID: "request-1", SessionID: "session", RuntimeID: "runtime", Command: json.RawMessage(`{"type":"setDesktopQueuedPrompt"}`)}
	ctx := withSubscription(context.Background(), source)
	if result, err := d.Dispatch(ctx, req, Admission{Primary: true}); err != nil || !result.Executed {
		t.Fatalf("dispatch %+v %v", result, err)
	}
	select {
	case got := <-observer.Messages:
		raw, err := json.Marshal(got)
		if err != nil || string(raw) != `{"type":"taskStateChanged","revision":1}` {
			t.Fatalf("notification %s %v", raw, err)
		}
	default:
		t.Fatal("other client missed mutation")
	}
	select {
	case got := <-source.Messages:
		t.Fatalf("source notified: %+v", got)
	default:
	}
	select {
	case got := <-feed.Messages:
		t.Fatalf("filtered feed notified: %+v", got)
	default:
	}
	if result, err := d.Dispatch(ctx, req, Admission{Primary: true}); err != nil || result.Executed {
		t.Fatalf("cached retry %+v %v", result, err)
	}
	select {
	case got := <-observer.Messages:
		t.Fatalf("retry broadcast %+v", got)
	default:
	}
	backend.fail = true
	req.RequestID = "request-2"
	if result, err := d.Dispatch(ctx, req, Admission{Primary: true}); err != nil || !strings.Contains(string(result.Outcome), `"status":"error"`) {
		t.Fatalf("failed mutation %+v %v", result, err)
	}
	select {
	case got := <-observer.Messages:
		t.Fatalf("failed mutation broadcast %+v", got)
	default:
	}
	backend.fail = false
	req.RequestID = "request-3"
	req.Command = json.RawMessage(`{"type":"cancelQueuedPrompt"}`)
	if _, err = d.Dispatch(ctx, req, Admission{Primary: true}); err != nil {
		t.Fatal(err)
	}
	select {
	case got := <-observer.Messages:
		if got.Type != "taskStateChanged" || got.Revision != 2 {
			t.Fatalf("revision %+v", got)
		}
	default:
		t.Fatal("second mutation missed")
	}
}
