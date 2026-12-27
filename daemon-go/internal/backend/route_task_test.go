package backend

import (
	"encoding/json"
	"net/http"
	"os"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestRouteTaskMatchesRust(t *testing.T) {
	b := evaluationFixture(t, `{}`)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	for i, fields := range []evalFields{
		{"candidates": []any{}},
		{"candidates": []any{}, "lastUsed": evalFields{"provider": "openCode2", "model": "m", "effort": "high"}},
		{"candidates": []any{evalFields{"provider": "claude"}}},
		{"candidates": []any{evalFields{"provider": "claude"}, evalFields{"provider": "codex"}}, "lastUsed": evalFields{"provider": "codex", "model": "m", "effort": "low"}},
		{"candidates": []any{evalFields{"provider": "codex", "models": []string{"other"}}}, "lastUsed": evalFields{"provider": "codex", "model": "m", "effort": "low"}},
	} {
		fields["type"] = "routeTask"
		fields["prompt"] = "task"
		got, want := request(goClient, 4510+i, fields), request(rustClient, 4510+i, fields)
		for _, p := range []evalFields{got, want} {
			d := p["decision"].(evalFields)
			if d["evalLatencyMs"] == nil {
				t.Fatal("missing latency")
			}
			delete(d, "evalLatencyMs")
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("case %d Go=%v Rust=%v", i, got, want)
		}
	}
}

func TestRouteTaskClassification(t *testing.T) {
	for _, tc := range []struct{ choice, confidence, reason, provider, model, effort, applied string }{
		{"demanding", "0.55", "class-map", "codex", "big", "high", "hard"},
		{"hard", "0.54", "low-class-confidence", "claude", "last", "low", ""},
		{"general", "0.8", "class-map+model-ineligible", "codex", "", "", "medium"},
		{"routine", "0.9", "class-map+provider-ineligible", "claude", "last", "low", "easy"},
		{"unknown", "1", "eval-missing-answer", "claude", "last", "low", ""},
		{"offline", "1", "eval-failed", "claude", "last", "low", ""},
	} {
		t.Run(tc.reason, func(t *testing.T) {
			b := evaluationFixture(t, `{"eval":{},"route_classes":{"demanding":{"model":"big","effort":"high"},"medium":{"provider":"codex","model":"missing","effort":"high"},"easy":{"provider":"amp"}}}`)
			b.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
				var body struct {
					State     map[string]string
					Questions evalItems
				}
				if json.NewDecoder(req.Body).Decode(&body) != nil || body.State["task"] != "task" || body.State["project"] != "example" || len(body.Questions) != 1 || body.Questions["class"]["type"] != "choice" {
					t.Fatal("bad classifier request")
				}
				if tc.choice == "offline" {
					return evalReply(503, "offline")
				}
				return evalReply(200, `{"model":"jev","answers":{"class":{"type":"choice","choice":"`+tc.choice+`","confidence":`+tc.confidence+`,"probabilities":{}}}}`)
			})
			raw, err := b.routeTask(t.Context(), json.RawMessage(`{"type":"routeTask","prompt":"task","project":"example","candidates":[{"provider":"codex","models":["big"]},{"provider":"claude"}],"lastUsed":{"provider":"claude","model":"last","effort":"low"}}`))
			var out struct {
				Payload struct{ Decision storage.RouteDecision }
			}
			if err != nil || json.Unmarshal(raw, &out) != nil {
				t.Fatal("routing failed", err)
			}
			d := out.Payload.Decision
			val := func(v *string) string {
				if v == nil {
					return ""
				}
				return *v
			}
			if d.Reason != tc.reason || d.Target.Provider != tc.provider || val(d.Target.Model) != tc.model || val(d.Target.Effort) != tc.effort || val(d.AppliedClass) != tc.applied || val(d.Backend) != "typeSafe" {
				t.Fatalf("wrong route: %s", raw)
			}
			data, err := os.ReadFile(b.EvalLogPath)
			var log evalFields
			if err != nil || json.Unmarshal(data, &log) != nil || log["feature"] != "route" || log["reason"] != tc.reason || log["resolvedProvider"] != tc.provider {
				t.Fatal("invalid route log")
			}
		})
	}
}
