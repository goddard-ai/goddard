package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestBossViewActivatesBeforeReadingHumanState(t *testing.T) {
	ctx := context.Background()
	request := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"view"}}`)}
	active := false
	b := BossViewBackend{
		Enabled: func(context.Context) bool { return true },
		Activate: func(context.Context) error {
			active = true
			return nil
		},
		Snapshot: func(context.Context) (json.RawMessage, error) {
			if !active {
				t.Fatal("read before activation")
			}
			return json.RawMessage(`{"revision":4}`), nil
		},
	}
	if _, err := b.Handle(ctx, request, "employee"); err == nil || active {
		t.Fatal("agent received the human view or activated the service")
	}
	raw, err := b.Handle(ctx, request, "")
	if err != nil || string(raw) != `{"payload":{"result":{"type":"state","state":{"revision":4}},"type":"boss"},"status":"ok"}` {
		t.Fatalf("result=%s err=%v", raw, err)
	}
}

func TestBossViewScopesCoordinatorState(t *testing.T) {
	ctx := context.Background()
	request := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"view"}}`)}
	b := BossViewBackend{
		Enabled:     func(context.Context) bool { return true },
		Activate:    func(context.Context) error { return nil },
		FenceCaller: func(context.Context, string) error { return nil },
		Snapshot: func(context.Context) (json.RawMessage, error) {
			return json.RawMessage(`{
				"sessionId":"20000000-0000-4000-8000-000000000001",
				"counsel":{"reviewedActivity":"private-review"},
				"instructionPins":["private-obligation"],
				"employees":[
					{"sessionId":"20000000-0000-4000-8000-000000000002","bossAuthority":true},
					{"sessionId":"20000000-0000-4000-8000-000000000003","bossAuthority":true,"expired":true}
				]
			}`), nil
		},
	}
	for _, tt := range []struct {
		caller           string
		wantPins, denied bool
	}{
		{"20000000-0000-4000-8000-000000000001", true, false},
		{"20000000-0000-4000-8000-000000000002", false, false},
		{"20000000-0000-4000-8000-000000000004", false, true},
	} {
		raw, err := b.Handle(ctx, request, tt.caller)
		if tt.denied {
			if err == nil || raw != nil {
				t.Fatalf("unknown caller: result=%s err=%v", raw, err)
			}
			continue
		}
		if err != nil || strings.Contains(string(raw), "private-review") || strings.Contains(string(raw), "private-obligation") != tt.wantPins {
			t.Fatalf("caller=%s result=%s err=%v", tt.caller, raw, err)
		}
	}
}

func TestBossHumanResources(t *testing.T) {
	const id = "10000000-0000-4000-8000-000000000001"
	const clear = `{"type":"clearResourceLock","reservationId":"` + id + `"}`
	const status = `{"type":"resourceStatus"}`
	activated, calls := 0, 0
	enabled := true
	var selected string
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		ReadSettings: func() ([]byte, error) { return json.Marshal(map[string]bool{"boss_experiment_enabled": enabled}) },
		Activate:     func(context.Context) error { activated++; return nil },
		Resources: func(s string) (any, error) {
			calls++
			selected = s
			return map[string]bool{"lease_status_supported": true}, nil
		},
	}
	run := func(op, caller string) error {
		reply, err := b.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"boss","operation":` + op + `}`)}, caller)
		if err == nil && (!strings.Contains(string(reply), `"type":"resources"`) || !strings.Contains(string(reply), `"lease_status_supported":true`)) {
			t.Fatalf("wire: %s", reply)
		}
		return err
	}
	for _, op := range []string{status, clear} {
		if err := run(op, id); err == nil {
			t.Fatal("agent managed host reservations")
		}
	}
	for _, op := range []string{`{"type":"clearResourceLock"}`, `{"type":"clearResourceLock","reservationId":"invalid"}`, `{"type":"resourceStatus","reservationId":"` + id + `"}`} {
		if err := run(op, ""); err == nil {
			t.Fatal("accepted invalid arguments")
		}
	}
	enabled = false
	if err := run(clear, ""); err == nil || activated != 0 || calls != 0 {
		t.Fatal("unauthorized operation reached broker")
	}
	enabled = true
	if err := run(clear, ""); err != nil || selected != id {
		t.Fatalf("clear: %v", err)
	}
	if err := run(status, ""); err != nil || selected != "" || calls != 2 || activated != 2 {
		t.Fatalf("status: %v", err)
	}
}

func TestBossRosterPreservesCallerAuthority(t *testing.T) {
	const caller = "10000000-0000-4000-8000-000000000001"
	activated := false
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		ReadSettings: func() ([]byte, error) { return []byte(`{"boss_experiment_enabled":true}`), nil },
		Activate:     func(context.Context) error { activated = true; return nil },
		Roster: func(_ context.Context, agent string) (string, error) {
			if !activated || agent != caller {
				t.Fatal("missing activation or caller authority")
			}
			return "fixture", nil
		},
	}
	reply, err := b.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"roster"}}`)}, caller)
	if err != nil || !strings.Contains(string(reply), `"roster":"fixture"`) || !strings.Contains(string(reply), `"type":"roster"`) {
		t.Fatalf("roster: %s %v", reply, err)
	}
}

func TestBossPolicyWireAuthority(t *testing.T) {
	const caller = "10000000-0000-4000-8000-000000000001"
	const op = `{"type":"setResourcePolicy","expectedRevision":0,"modelLimits":[]}`
	enabled := false
	writes := 0
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		Activate:     func(context.Context) error { return nil },
		ReadSettings: func() ([]byte, error) { return json.Marshal(map[string]bool{"boss_experiment_enabled": enabled}) },
		SetResourcePolicy: func(_ context.Context, agent string, raw json.RawMessage) (json.RawMessage, error) {
			writes++
			if agent != caller || string(raw) != op {
				t.Fatal("changed caller or policy")
			}
			return json.RawMessage(`{"revision":1,"modelLimits":[]}`), nil
		},
	}
	req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":` + op + `}`)}
	if _, err := b.Handle(t.Context(), req, caller); err == nil || writes != 0 {
		t.Fatal("disabled policy reached storage")
	}
	enabled = true
	data, err := b.Handle(t.Context(), req, caller)
	if err != nil || writes != 1 || !strings.Contains(string(data), `"type":"resourcePolicySet"`) {
		t.Fatalf("result %s: %v", data, err)
	}
}

func TestBossFileWire(t *testing.T) {
	const caller = "10000000-0000-4000-8000-000000000001"
	calls := 0
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		Activate:     func(context.Context) error { return nil },
		ReadSettings: func() ([]byte, error) { return []byte("{}"), nil },
		FileOperation: func(_ context.Context, agent, kind, name, content string) (any, error) {
			calls++
			if agent != caller || kind != "writeFile" || name != "plans/a" || content != "" {
				t.Fatal(agent, kind, name, content)
			}
			return map[string]string{"type": "saved"}, nil
		},
	}
	send := func(op string) (json.RawMessage, error) {
		return b.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"boss","operation":` + op + `}`)}, caller)
	}
	for _, bad := range []string{`{"type":"writeFile","path":"plans/a"}`, `{"type":"writeFile","path":"plans/a","content":null}`, `{"type":"readFile","path":"plans/a","content":"bad"}`, `{"type":"listFiles","path":null}`} {
		if _, err := send(bad); err == nil || calls != 0 {
			t.Fatal(bad, err)
		}
	}
	raw, err := send(`{"type":"writeFile","path":"plans/a","content":""}`)
	if err != nil || calls != 1 || !strings.Contains(string(raw), `"type":"saved"`) {
		t.Fatal(string(raw), err)
	}
}

func TestBossPlanEditProjectsCommittedState(t *testing.T) {
	const caller = "20000000-0000-4000-8000-000000000001"
	calls := 0
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		Activate:     func(context.Context) error { return nil },
		ReadSettings: func() ([]byte, error) { return []byte("{}"), nil },
		EditRoster: func(_ context.Context, agent string, op map[string]json.RawMessage) (json.RawMessage, error) {
			calls++
			if agent != caller || string(op["type"]) != `"updatePlanItems"` || string(op["items"]) != "[]" {
				t.Fatal(agent, op)
			}
			return json.RawMessage(`{"revision":5,"instructionPins":["private"],"counsel":{"reviewedActivity":"private"},"planning":[{"sessionId":"` + caller + `"}]}`), nil
		},
	}
	req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"updatePlanItems","plan":"demo.md","items":[]}}`)}
	raw, err := b.Handle(t.Context(), req, caller)
	if err != nil || calls != 1 || !strings.Contains(string(raw), `"revision":5`) || strings.Contains(string(raw), "private") {
		t.Fatal(string(raw), err)
	}
}

func TestBossAvatarStyleHumanOnly(t *testing.T) {
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		Activate:     func(context.Context) error { return nil },
		ReadSettings: func() ([]byte, error) { return []byte("{}"), nil },
		EditRoster: func(_ context.Context, agent string, op map[string]json.RawMessage) (json.RawMessage, error) {
			if agent != "" || string(op["avatarStyle"]) != `"mascots"` {
				t.Fatal(agent, op)
			}
			return json.RawMessage(`{"revision":7}`), nil
		},
	}
	req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"setAvatarStyle","avatarStyle":"mascots"}}`)}
	if _, err := b.Handle(t.Context(), req, "agent"); err == nil {
		t.Fatal("agent changed style")
	}
	if raw, err := b.Handle(t.Context(), req, ""); err != nil || !strings.Contains(string(raw), `"revision":7`) {
		t.Fatal(string(raw), err)
	}
}

func TestBossPlanApprovalHumanOnly(t *testing.T) {
	b := BossViewBackend{Enabled: func(context.Context) bool { return true }, FinalizePlan: func(context.Context, map[string]json.RawMessage) (any, error) {
		t.Fatal("scoped approval reached storage")
		return nil, nil
	}}
	req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"finalizePlan","planFile":"demo.md"}}`)}
	if _, err := b.Handle(t.Context(), req, "20000000-0000-4000-8000-000000000001"); err == nil || !strings.Contains(err.Error(), "user-only") {
		t.Fatal(err)
	}
}

func TestCounselStateScope(t *testing.T) {
	const id = "20000000-0000-4000-8000-000000000001"
	enabled := false
	fenced := false
	writes := 0
	snapshot := json.RawMessage(`{"private":"never","counsel":{"sessionId":"` + id + `","revision":3}}`)
	b := BossViewBackend{
		Enabled:      func(context.Context) bool { return true },
		Activate:     func(context.Context) error { return nil },
		ReadSettings: func() ([]byte, error) { return json.Marshal(map[string]bool{"counsel_experiment_enabled": enabled}) },
		FenceCaller:  func(context.Context, string) error { fenced = true; return nil },
		Snapshot:     func(context.Context) (json.RawMessage, error) { return snapshot, nil },
		EditRoster: func(_ context.Context, caller string, _ map[string]json.RawMessage) (json.RawMessage, error) {
			if caller != "" {
				t.Fatal("agent changed Counsel identity")
			}
			writes++
			return snapshot, nil
		},
	}
	call := func(caller, action string, ok bool) {
		t.Helper()
		req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"counsel","action":` + action + `}}`)}
		raw, err := b.Handle(t.Context(), req, caller)
		if (err == nil) != ok {
			t.Fatalf("%s: %v", action, err)
		}
		if ok && (strings.Contains(string(raw), "never") || !strings.Contains(string(raw), `"type":"counsel"`) || !strings.Contains(string(raw), `"revision":3`)) {
			t.Fatal(string(raw))
		}
	}
	const view = `{"type":"view"}`
	call("", view, false)
	enabled = true
	call("", view, true)
	call(id, view, true)
	if !fenced {
		t.Fatal("scoped read escaped retirement fence")
	}
	call("30000000-0000-4000-8000-000000000002", view, false)
	call(id, `{"type":"rename","name":"New"}`, false)
	call("", `{"type":"regenerateAvatar","extra":1}`, false)
	call("", `{"type":"regenerateAvatar"}`, true)
	call("", `{"type":"rename","name":"New"}`, true)
	snapshot = nil
	empty, err := b.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"counsel","action":{"type":"view"}}}`)}, "")
	if err != nil || !strings.Contains(string(empty), `"revision":0`) || !strings.Contains(string(empty), `"recommendations":[]`) {
		t.Fatalf("new roster: %s %v", empty, err)
	}
	if writes != 2 {
		t.Fatalf("edits: %d", writes)
	}
}

func TestCounselIngressReadBoundary(t *testing.T) {
	target := &fallbackBackend{}
	allowed := true
	ingress := counselIngress{backend: target, task: "advisor", runtime: "current", access: func(context.Context, string) (bool, error) { return allowed, nil }}
	req := transport.Request{StableIngress: true, SessionID: "advisor", RuntimeID: "current"}
	check := func(command string, ok bool) {
		t.Helper()
		target.called = false
		req.Command = json.RawMessage(command)
		_, err := ingress.Handle(t.Context(), req, "advisor")
		if (err == nil) != ok || target.called != ok {
			t.Fatalf("%s: called=%t err=%v", command, target.called, err)
		}
	}
	const read = `{"type":"agentReadSession"}`
	check(read, true)
	check(`{"type":"agentHistorySearch"}`, true)
	check(`{"type":"boss","operation":{"type":"context"}}`, true)
	check(`{"type":"boss","operation":{"type":"counsel","action":{"type":"view"}}}`, true)
	check(`{"type":"boss","operation":{"type":"counsel","action":{"type":"decide"}}}`, false)
	check(`{"type":"boss","operation":{"type":"summon"}}`, false)
	check(`{"type":"boss","operation":{"type":"projects","action":{"type":"delete"}}}`, false)
	check(`{"type":"agentComputerUse"}`, false)
	req.RuntimeID = "stale"
	check(read, false)
	req.RuntimeID = "current"
	allowed = false
	check(read, false)
}
