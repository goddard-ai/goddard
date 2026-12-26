package backend

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestBossSummonRoutesCallerAndReturnsAdmission(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const caller = "20000000-0000-4000-8000-000000000002"
	ctx := context.Background()
	calls := 0
	b := BossSummonBackend{
		Enabled: func(context.Context) bool { return true },
		Submit: func(_ context.Context, agent string, input BossSummonRequest) (BossSummonResult, error) {
			calls++
			if agent != caller || input.JobTitle != "Research" || input.WorkGoal != "actor" || input.RequestID == nil || *input.RequestID != task {
				t.Fatalf("caller=%s input=%+v", agent, input)
			}
			position := uint64(2)
			return BossSummonResult{SessionID: task, State: "queued", Admission: &BossSummonAdmission{Provider: "codex", Model: "fixture", QueuePosition: &position}}, nil
		},
	}
	request := transport.Request{RequestID: task, SessionID: caller, StableIngress: true, Command: json.RawMessage(`{"type":"boss","operation":{"type":"summon","name":"Research","prompt":"Start","project":"/fixture","workGoal":"actor"}}`)}
	direct := request
	direct.StableIngress = false
	if _, err := b.Handle(ctx, direct, caller); err == nil {
		t.Fatal("accepted a Boss summon outside scoped runtime ingress")
	}
	wrongScope := request
	wrongScope.SessionID = task
	if _, err := b.Handle(ctx, wrongScope, caller); err == nil {
		t.Fatal("accepted a Boss summon with a mismatched agent scope")
	}
	body, err := b.Handle(ctx, request, caller)
	if err != nil || !strings.Contains(string(body), `"status":"ok"`) || !strings.Contains(string(body), `"type":"summoned"`) || !strings.Contains(string(body), `"queuePosition":2`) {
		t.Fatalf("summon outcome=%s err=%v", body, err)
	}
	for _, extra := range []string{`,"jobTitle":"duplicate"`, `,"unknown":true`, `,"workspace":"adopt"`, `,"allowBurst":null`} {
		bad := request
		bad.Command = json.RawMessage(strings.TrimSuffix(string(request.Command), "}}") + extra + "}}")
		if _, err := b.Handle(ctx, bad, caller); err == nil {
			t.Fatalf("accepted malformed summon with %s", extra)
		}
	}
	if calls != 1 {
		t.Fatalf("malformed summon reached the service: %d calls", calls)
	}
}
