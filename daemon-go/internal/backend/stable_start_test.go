package backend

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"testing"
)

func TestStableStartRejectsUnsupportedOrMalformedWireOptions(t *testing.T) {
	for _, tc := range []struct {
		raw   string
		valid bool
	}{
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"model":"m","reasoningEffort":"high"}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask"}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":true}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"readOwnTranscript":true}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"readOwnTranscript":null}}`, false},
		{`{"type":"start","options":{"provider":"codex","binary":"codex","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"readOwnTranscript":"true"}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"providerCursor":{"provider":"devin"}}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"providerCursor":{"provider":"codex","threadId":"old"}}}`, true},
		{`{"type":"start","options":{"provider":"codex","binary":"codex","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"providerCursor":{"provider":"claude"}}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"model":1}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","mode":"ask","computerUseEnabled":false}}`, false},
	} {
		_, err := parseStableStart(json.RawMessage(tc.raw))
		if (err == nil) != tc.valid {
			t.Fatalf("%s: %v", tc.raw, err)
		}
	}
}

func TestFreshRouteBlocksCommandsUntilStartupFinishes(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &stopFixture{task: task}
	backend := &StableRuntimeBackend{Hub: hub, NewID: func() (string, error) { return "00000000-0000-4000-8000-000000000003", nil }}
	route, err := backend.bindFresh(task, runtime, owner)
	if err != nil {
		t.Fatal(err)
	}
	locked := true
	defer func() {
		if locked {
			route.mu.Unlock()
		}
		backend.Unbind(task, runtime)
	}()
	entered := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		close(entered)
		_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"cancel"}`)}, "")
		done <- err
	}()
	<-entered
	select {
	case err := <-done:
		t.Fatalf("command passed the startup gate: %v", err)
	case <-time.After(50 * time.Millisecond):
	}
	if owner.calls.Load() != 0 {
		t.Fatal("Stop reached the owner before startup completed")
	}
	route.mu.Unlock()
	locked = false
	select {
	case err := <-done:
		if err != nil || owner.calls.Load() != 1 {
			t.Fatalf("Stop after startup: calls=%d err=%v", owner.calls.Load(), err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("Stop did not resume after startup")
	}
}

func TestStableStartChecksIntegrationBeforeHostAdmission(t *testing.T) {
	ctx := context.Background()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	blocked := errors.New("synthetic integration gate")
	backend := &StableRuntimeBackend{Hub: hub, Start: &StableStartConfig{Manager: &storage.StableRuntimeManager{}, Root: "synthetic", Credential: "synthetic", Context: ctx, OnExit: func(string, string, RuntimePumpExit) {}, ValidateLaunch: func(provider string) error {
		if provider != "codex" {
			t.Error("unexpected provider")
		}
		return blocked
	}}}
	req := transport.Request{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeID: "00000000-0000-4000-8000-000000000002", Command: json.RawMessage(`{"type":"start","options":{"provider":"codex","binary":"fixture","cwd":"/nonexistent-fixture","mode":"ask","computerUseEnabled":false}}`)}
	if _, err := backend.handleStart(ctx, req, ""); !errors.Is(err, blocked) {
		t.Fatal("unsupported integration was not fenced before admission")
	}
}

func TestStableStartRequiresIngressForAgentLaunch(t *testing.T) {
	ctx := context.Background()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	launchCalls := 0
	b := &StableRuntimeBackend{Hub: hub, Start: &StableStartConfig{Manager: &storage.StableRuntimeManager{}, Root: "fixture", Credential: "fixture", Context: ctx, OnExit: func(string, string, RuntimePumpExit) {}, AgentLaunch: func(_ context.Context, task string) (*storage.StableAgentLaunch, error) {
		launchCalls++
		return &storage.StableAgentLaunch{HelperPath: "fixture"}, nil
	}}}
	command, _ := json.Marshal(map[string]any{"type": "start", "options": map[string]any{"provider": "codex", "binary": "fixture", "cwd": t.TempDir(), "mode": "ask", "computerUseEnabled": false}})
	req := transport.Request{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeID: "00000000-0000-4000-8000-000000000002", Command: command}
	if _, err := b.handleStart(ctx, req, ""); err == nil || err.Error() != "agent launch requires supervised ingress" || launchCalls != 1 {
		t.Fatalf("agent start without ingress: %v, calls=%d", err, launchCalls)
	}
}
