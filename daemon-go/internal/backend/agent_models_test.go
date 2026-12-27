package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAgentModelsMatchRust(t *testing.T) {
	rustRoot := t.TempDir()
	db := seedHydrationDB(t, rustRoot, true, false, false, false)
	if _, err := db.Exec("UPDATE sessions SET model='gpt-test',reasoning_effort='low'"); err != nil {
		t.Fatal(err)
	}
	sessions, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	const doc = `{"agent_tools_enabled":true}`
	if err := os.MkdirAll(filepath.Join(rustRoot, ".goddard"), 0700); err != nil {
		t.Fatal(err)
	}
	for _, dir := range []string{rustRoot, filepath.Join(rustRoot, ".goddard")} {
		if err := os.WriteFile(filepath.Join(dir, "settings.json"), []byte(doc), 0600); err != nil {
			t.Fatal(err)
		}
	}
	b := evaluationFixture(t, doc)
	b.PlanProviders = &FixtureProviderProbeBackend{Sessions: sessions}
	goClient, rustClient := worktreeOracleClientsIn(t, b, rustRoot)
	request := nativeRequester(t)
	cmd := map[string]any{"type": "agentListModels"}
	got, want := request(goClient, 4001, cmd), request(rustClient, 4001, cmd)
	if !reflect.DeepEqual(got, want) || len(got["options"].([]any)) != 1 {
		t.Fatalf("Go %v Rust %v", got, want)
	}
}

func TestAgentModelHistory(t *testing.T) {
	high, fast, large := "high", "fast", "large"
	uses := []storage.SessionModelUse{
		{Provider: "openCode2", Model: "gpt-test", Updated: 44},
		{Provider: "codex", Model: "gpt-test", Updated: 1, Tier: &fast, Window: &large},
		{Provider: "claude", Model: "claude-test", Updated: 7},
		{Provider: "codex", Model: "gpt-test", Updated: 7},
		{Provider: "codex", Model: "gpt-test", Updated: 3, Effort: &high},
		{Provider: "pi", Model: "default", Updated: 60},
	}
	got := agentModelHistory(uses, []string{"pi"}, true)
	want := []storage.SessionModelUse{{Model: "auto"}, uses[2], {Provider: "codex", Model: "gpt-test", Updated: 7, Effort: &high}, {Provider: "openCode", Model: "gpt-test", Updated: 44}}
	if !reflect.DeepEqual(got, want) {
		t.Fatal(got)
	}
	sessions := storage.NewLiveSessions(nil)
	if err := sessions.Put(map[string]json.RawMessage{"id": json.RawMessage(`"` + fixtureID + `"`), "provider": json.RawMessage(`"codex"`), "incognito": json.RawMessage("true")}); err != nil {
		t.Fatal(err)
	}
	if list, err := sessions.SessionModelUses(); err != nil || len(list) != 0 {
		t.Fatalf("incognito leak %v %v", list, err)
	}
	b := evaluationFixture(t, `{}`)
	b.PlanProviders = &FixtureProviderProbeBackend{Sessions: sessions}
	if _, err := b.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"agentListModels"}`)}, fixtureID); err == nil {
		t.Fatal("agent tools disabled")
	}
}
