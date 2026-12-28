package backend

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestStableDriverControls(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub, Sessions: live}
	owner := &stopFixture{task: fixtureID}
	if err := b.Bind(fixtureID, fixtureProject, owner); err != nil {
		t.Fatal(err)
	}
	const run = `{"type":"runComputerTool","request":{"callId":"a","tool":"status","arguments":{}}}`
	for _, tc := range []struct{ command, fail string }{
		{`{"type":"cancelComputerUse"}`, ""},
		{`{"type":"refreshBackgroundWork"}`, ""},
		{`{"type":"stopBackgroundWork","key":{"kind":"subagent","providerId":"p"},"controlId":"c"}`, ""},
		{`{"type":"stopBackgroundWork","key":{"kind":"other","providerId":"p"},"controlId":"c"}`, "invalid background-work key"},
		{run, ""},
		{`{"type":"rejectComputerTool","request":{"callId":"a","tool":"status","arguments":null},"reason":"declined"}`, ""},
		{`{"type":"runComputerTool","request":{}}`, "invalid computer tool request"},
		{`{"type":"fork","turnsToRemove":3}`, "conversation forking is not supported"},
		{`{"type":"rollback","turns":0}`, "rollback is not supported"},
		{`{"type":"rollback","turns":-1}`, "invalid turn count"},
	} {
		req := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(tc.command)}
		out, err := b.Handle(t.Context(), req, "")
		if tc.fail == "" {
			if err != nil || string(out) != `{"status":"ok","payload":{"type":"ack"}}` {
				t.Fatalf("%s: %s %v", tc.command, out, err)
			}
		} else if err == nil || !strings.Contains(err.Error(), tc.fail) {
			t.Fatalf("%s: %v", tc.command, err)
		}
		if _, err = b.Handle(t.Context(), req, fixtureID); err == nil {
			t.Fatal("agent control accepted")
		}
		req.RuntimeID = fixtureID
		if _, err = b.Handle(t.Context(), req, ""); err == nil {
			t.Fatal("stale runtime accepted")
		}
	}
	if owner.calls.Load() != 0 {
		t.Fatal("control stopped provider turn")
	}
	raw := fmt.Sprintf(`{"employees":[{"sessionId":%q,"workGoal":"assistant","state":"working","requestFingerprint":"fixture"}]}`, fixtureID)
	if _, err := boss.SaveSnapshot(t.Context(), db, nil, []byte(raw)); err != nil {
		t.Fatal(err)
	}
	if _, err := b.Handle(t.Context(), transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(run)}, ""); err == nil || !strings.Contains(err.Error(), "Assistant") {
		t.Fatalf("assistant permission: %v", err)
	}
}
