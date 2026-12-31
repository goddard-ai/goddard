package backend

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestAgentChildRouting(t *testing.T) {
	binary := filepath.Join(t.TempDir(), "fixture")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	live := storage.NewLiveSessions(nil)
	for i, provider := range []string{"codex", "claude", "pi", "codex"} {
		id := []string{fixtureID, "21000000-0000-4000-8000-000000000002", "21000000-0000-4000-8000-000000000003", "21000000-0000-4000-8000-000000000004"}[i]
		data, _ := json.Marshal(map[string]any{"id": id, "provider": provider, "updated_at": i + 1, "incognito": i == 3})
		var row map[string]json.RawMessage
		if err := json.Unmarshal(data, &row); err != nil {
			t.Fatal(err)
		}
		if err := live.Put(row); err != nil {
			t.Fatal(err)
		}
	}
	doc := map[string]any{"disabled_providers": []string{"pi"}, "provider_binary_overrides": map[string]string{"codex": binary, "claude": binary, "pi": binary}, "route_classes": map[string]any{"hard": map[string]string{"provider": "codex", "effort": "high"}}}
	for _, configured := range []bool{false, true} {
		if configured {
			doc["eval"] = map[string]string{"backend": "typeSafe"}
		}
		raw, _ := json.Marshal(doc)
		b := evaluationFixture(t, string(raw))
		b.PlanProviders = &FixtureProviderProbeBackend{Sessions: live}
		b.PlanProviders.Config.CacheDir = t.TempDir()
		calls := 0
		b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
			calls++
			var body struct{ State map[string]string }
			if json.NewDecoder(req.Body).Decode(&body) != nil || body.State["task"] != "choose" || body.State["project"] != "repo" {
				t.Fatal("incorrect routing context")
			}
			return evalReply(200, `{"model":"jev","answers":{"class":{"type":"choice","choice":"hard","confidence":0.91,"probabilities":{}}}}`)
		})
		decision, err := b.routeAgentChild(t.Context(), "/fixture/repo", "choose")
		if err != nil {
			t.Fatal(err)
		}
		if configured {
			if calls != 1 || decision.Reason != "class-map" || decision.Target.Provider != "codex" || decision.Target.Effort == nil || *decision.Target.Effort != "high" {
				t.Fatalf("classifier: %+v", decision)
			}
		} else if calls != 0 || decision.Reason != "eval-unconfigured" || decision.Target.Provider != "claude" {
			t.Fatalf("fallback: %+v", decision)
		}
		record, err := os.ReadFile(b.EvalLogPath)
		if err != nil || !strings.Contains(string(record), `"feature":"route"`) {
			t.Fatalf("decision missing: %v", err)
		}
	}
}
