package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAgentReadScopeAndThreadResolution(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	original, err := live.Hydrate(context.Background(), fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	const side = "00000000-0000-4000-8000-000000000021"
	const foreign = "00000000-0000-4000-8000-000000000022"
	const managed = "00000000-0000-4000-8000-000000000023"
	clone := func(id string) map[string]json.RawMessage {
		result := map[string]json.RawMessage{}
		for k, v := range original {
			result[k] = append(json.RawMessage(nil), v...)
		}
		result["id"], _ = json.Marshal(id)
		return result
	}
	original["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"shared"}`)
	if err = live.Put(original); err != nil {
		t.Fatal(err)
	}
	child := clone(side)
	child["provider_cursor"] = json.RawMessage(`null`)
	child["side_chat_of"], _ = json.Marshal(fixtureID)
	if err = live.Put(child); err != nil {
		t.Fatal(err)
	}
	other := clone(foreign)
	other["provider_cursor"] = json.RawMessage(`{"provider":"claude","sessionId":"shared"}`)
	if err = live.Put(other); err != nil {
		t.Fatal(err)
	}
	managedRow := clone(managed)
	managedRow["provider_cursor"] = json.RawMessage(`null`)
	managedRow["boss_managed"] = json.RawMessage(`true`)
	if err = live.Put(managedRow); err != nil {
		t.Fatal(err)
	}
	enabled := false
	b := AgentReadBackend{Sessions: live, ToolsEnabled: func() bool { return enabled }}
	read := func(agent string, command map[string]any) (agentTranscript, error) {
		t.Helper()
		raw, _ := json.Marshal(command)
		data, err := b.Handle(context.Background(), transport.Request{SessionID: fixtureID, Command: raw}, agent)
		if err != nil {
			return agentTranscript{}, err
		}
		var result struct {
			Payload struct {
				Transcript agentTranscript `json:"transcript"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(data, &result); err != nil {
			t.Fatal(err)
		}
		return result.Payload.Transcript, nil
	}
	if got, err := read(fixtureID, map[string]any{"type": "agentReadSession"}); err != nil || got.TaskID != fixtureID || len(got.Items) == 0 {
		t.Fatalf("self read: %+v %v", got, err)
	}
	if got, err := read(side, map[string]any{"type": "agentReadSession", "taskId": fixtureID, "turn": 1}); err != nil || got.TaskID != fixtureID || len(got.Items) == 0 {
		t.Fatalf("parent read: %+v %v", got, err)
	}
	if _, err := read(side, map[string]any{"type": "agentReadSession", "taskId": foreign}); err == nil {
		t.Fatal("foreign read bypassed disabled tools")
	}
	enabled = true
	if got, err := read(side, map[string]any{"type": "agentReadSession", "taskId": foreign}); err != nil || got.TaskID != foreign {
		t.Fatalf("cross task read: %+v %v", got, err)
	}
	if _, err := read(side, map[string]any{"type": "agentReadSession", "taskId": managed}); err == nil {
		t.Fatal("managed target bypassed Boss authority")
	}
	if _, err := read(managed, map[string]any{"type": "agentReadSession", "taskId": fixtureID}); err == nil {
		t.Fatal("managed caller bypassed Boss authority")
	}
	if _, err := read(side, map[string]any{"type": "agentReadSession", "threadId": "shared"}); err == nil || !strings.Contains(err.Error(), "matches 2 tasks") {
		t.Fatalf("ambiguous thread: %v", err)
	}
	if got, err := read(side, map[string]any{"type": "agentReadSession", "threadId": " shared ", "provider": "claude"}); err != nil || got.TaskID != foreign {
		t.Fatalf("disambiguated thread: %+v %v", got, err)
	}
	if _, err := read(side, map[string]any{"type": "agentReadSession", "taskId": fixtureID, "turn": 99}); err == nil {
		t.Fatal("missing turn accepted")
	}
	if _, err := read("", map[string]any{"type": "agentReadSession"}); err == nil {
		t.Fatal("unscoped read without target accepted")
	}

	b.DB = db
	enabled = false
	roster := fmt.Sprintf(`{"employees":[{"sessionId":"%s"},{"sessionId":"%s","supervisorId":"%s"},{"sessionId":"%s","supervisorId":"%s"}]}`, fixtureID, foreign, fixtureID, managed, foreign)
	rev, err := boss.SaveSnapshot(t.Context(), db, nil, json.RawMessage(roster))
	if err != nil {
		t.Fatal(err)
	}
	cmd := map[string]any{"type": "agentReadSession", "taskId": managed}
	if got, err := read(fixtureID, cmd); err != nil || got.TaskID != managed {
		t.Fatalf("indirect supervisor denied: %v", err)
	}
	if _, err := read(managed, map[string]any{"type": "agentReadSession", "taskId": fixtureID}); err == nil {
		t.Fatal("employee read supervisor")
	}
	if _, err := read(side, cmd); err == nil {
		t.Fatal("unrelated caller read managed task")
	}
	if _, err := read("", cmd); err != nil {
		t.Fatalf("human denied managed task: %v", err)
	}
	// Change the chain to a cycle detached from the former supervisor.
	roster = strings.Replace(roster, `"supervisorId":"`+fixtureID+`"`, `"supervisorId":"`+managed+`"`, 1)
	if _, err := boss.SaveSnapshot(t.Context(), db, &rev, json.RawMessage(roster)); err != nil {
		t.Fatal(err)
	}
	if _, err := read(fixtureID, cmd); err == nil {
		t.Fatal("stale grant survived supervision change")
	}
}
