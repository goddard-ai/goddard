package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestEvalUsageReadsRustDecisionLog(t *testing.T) {
	path := filepath.Join(t.TempDir(), "eval-decisions.jsonl")
	backend := &CandidateSettingsBackend{EvalLogPath: path}
	request := transport.Request{Command: json.RawMessage(`{"type":"loadEvalUsage"}`)}
	check := func(expected string) {
		t.Helper()
		actual, err := backend.Handle(context.Background(), request, "")
		if err != nil {
			t.Fatal(err)
		}
		var got, want any
		if json.Unmarshal(actual, &got) != nil || json.Unmarshal([]byte(expected), &want) != nil || !reflect.DeepEqual(got, want) {
			t.Fatalf("eval usage = %s; want %s", actual, expected)
		}
	}
	check(`{"status":"ok","payload":{"type":"evalUsage","stats":{
		"totals":{"calls":0,"callsWithUsage":0,"inputTokens":0,"outputTokens":0},
		"features":{},"routeClassCounts":{},"providerRouteClassCounts":{}
	}}}`)
	log := `{"feature":"route","model":"jev","usage":{"inputTokens":10,"outputTokens":2},"class":"medium","reason":"class-map+phase-planning"}
{"feature":"route","model":"jev","usage":{"input_tokens":6,"output_tokens":3},"appliedClass":"routine","reason":"class-map"}
{"feature":"route","model":"jev","class":"hard","reason":"low-class-confidence"}
{"feature":"route-class","class":"general","resolvedProvider":"openCode2"}
{"feature":"route-class","class":"easy","resolvedProvider":"unknown"}
{"feature":"route-override","resolvedModel":"unused"}
{"feature":"memory-rank","error":"failed"}
{"feature":"route","usage":{"inputTokens":-1}}
{"feature":"torn"`
	if err := os.WriteFile(path, []byte(log), 0600); err != nil {
		t.Fatal(err)
	}
	check(`{"status":"ok","payload":{"type":"evalUsage","stats":{
		"totals":{"calls":4,"callsWithUsage":2,"inputTokens":16,"outputTokens":5},
		"features":{
			"route":{"calls":3,"callsWithUsage":2,"inputTokens":16,"outputTokens":5},
			"memory-rank":{"calls":1,"callsWithUsage":0,"inputTokens":0,"outputTokens":0}
		},"routeClassCounts":{"easy":1,"hard":1},"providerRouteClassCounts":{"openCode":{"medium":1}}
	}}}`)
	if _, err := backend.Handle(context.Background(), request, "agent"); err == nil {
		t.Fatal("agent credential could read evaluation usage")
	}
}
