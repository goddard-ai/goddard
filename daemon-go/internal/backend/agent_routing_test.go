package backend

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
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
		if configured {
			auto := "auto"
			runtime := &StableRuntimeBackend{Sessions: live, createAgentTask: &agentTaskCreator{settings: b}}
			selected, err := runtime.ResolveBossSelection(t.Context(), "21000000-0000-4000-8000-000000000005", "/fixture/repo", BossSummonRequest{Model: &auto, Prompt: "choose"})
			if err != nil || selected.Route == nil || selected.Provider != "codex" || selected.Effort != "high" || selected.Model == "" || selected.Model == "auto" || calls != 2 {
				t.Fatalf("routed Boss selection: %s %s %s, calls=%d: %v", selected.Provider, selected.Model, selected.Effort, calls, err)
			}
		}
		record, err := os.ReadFile(b.EvalLogPath)
		if err != nil || !strings.Contains(string(record), `"feature":"route"`) {
			t.Fatalf("decision missing: %v", err)
		}
	}
}

func TestAgentChildTraits(t *testing.T) {
	var child storage.AgentChild
	child.Provider = "codex"
	child.Model = "new-medium"
	child.Parent = map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "reasoning_effort": json.RawMessage(`"Extra High"`)}
	def := "low"
	catalog := []providers.Model{{ID: "new", ReasoningEfforts: []providers.ModelOption{{ID: "medium"}}, DefaultReasoningEffort: &def}}
	if err := applyChildTraits(childSelection{}, &child, catalog); err != nil || child.Effort != "low" {
		t.Fatalf("ineligible inherited effort %s: %v", child.Effort, err)
	}
	catalog[0].ReasoningEfforts = append(catalog[0].ReasoningEfforts, providers.ModelOption{ID: "xhigh"})
	if err := applyChildTraits(childSelection{}, &child, catalog); err != nil || child.Effort != "xhigh" {
		t.Fatalf("normalized effort %s: %v", child.Effort, err)
	}
	explicit := "future"
	if err := applyChildTraits(childSelection{ReasoningEffort: &explicit}, &child, catalog); err != nil || child.Effort != "future" {
		t.Fatalf("explicit effort %s: %v", child.Effort, err)
	}
	child.Provider = "claude"
	if err := applyChildTraits(childSelection{}, &child, catalog); err != nil || child.Effort != "" {
		t.Fatalf("cross-provider inheritance %s: %v", child.Effort, err)
	}
}

func TestAgentChildProviderOptions(t *testing.T) {
	for _, tc := range []struct {
		provider, field, value string
		valid                  bool
	}{
		{"amp", "service_tier", "fast", true},
		{"copilot", "context_window", "long_context", true},
		{"claude", "context_window", "1m", true},
		{"openCode", "service_tier", "fast", false},
	} {
		row := map[string]json.RawMessage{}
		row["provider"], _ = json.Marshal(tc.provider)
		row[tc.field], _ = json.Marshal(tc.value)
		child := storage.AgentChild{Parent: row, Provider: tc.provider, Model: "model"}
		err := applyChildTraits(childSelection{}, &child, nil)
		if (err == nil) != tc.valid {
			t.Fatalf("%s: %v", tc.provider, err)
		}
		if !tc.valid {
			continue
		}
		got := child.ContextWindow
		if tc.field == "service_tier" {
			got = child.ServiceTier
		}
		if got == nil || *got != tc.value {
			t.Fatalf("lost inherited %s", tc.field)
		}
	}
}
func TestRestoreSavedLaunchOptions(t *testing.T) {
	var opts storage.StableAdmissionOptions
	row := map[string]json.RawMessage{"service_tier": json.RawMessage("null"), "context_window": json.RawMessage(`"long_context"`), "agent_preset": json.RawMessage(`"review"`)}
	if err := restoreSavedLaunchOptions(&opts, row); err != nil || opts.ServiceTier != nil || opts.ContextWindow == nil || *opts.ContextWindow != "long_context" || opts.AgentPreset == nil || *opts.AgentPreset != "review" {
		t.Fatalf("lost launch settings: %+v %v", opts, err)
	}
	row["agent_preset"] = json.RawMessage("true")
	if err := restoreSavedLaunchOptions(&opts, row); err == nil {
		t.Fatal("accepted invalid preset")
	}
}

func TestBossSelectionConcreteModelAndEffort(t *testing.T) {
	child := storage.AgentChild{Provider: "codex", Parent: map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "reasoning_effort": json.RawMessage(`"Extra High"`)}}
	models := []providers.Model{{ID: "first"}, {ID: "primary", IsDefault: true, ReasoningEfforts: []providers.ModelOption{{ID: "xhigh"}}}}
	selected, err := resolveBossTraits(child, BossSummonRequest{}, models)
	if err != nil || selected.Model != "primary" || selected.Effort != "xhigh" {
		t.Fatal("catalog default or supervisor effort lost", err)
	}
	unsupported := "future"
	req := BossSummonRequest{ReasoningEffort: &unsupported}
	if _, err = resolveBossTraits(child, req, models); err == nil {
		t.Fatal("unknown effort accepted for listed model")
	}
	child.Model = "unlisted"
	if selected, err = resolveBossTraits(child, req, models); err != nil || selected.Effort != "future" {
		t.Fatal("stale catalog prevented an explicit selection", err)
	}
	child.Model = ""
	if _, err = resolveBossTraits(child, BossSummonRequest{}, nil); err == nil {
		t.Fatal("empty capacity pool admitted")
	}
}
