//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestDevinCatalogACPDeletesSessionAndCaches(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "devin")
	trace := filepath.Join(dir, "trace")
	t.Setenv("GODDARD_DEVIN_PROBE_TRACE", trace)
	program := `#!/usr/bin/env python3
import json, os, sys
assert sys.argv[1:] == ["acp"]
for line in sys.stdin:
 r=json.loads(line); method=r.get("method"); result={}
 if method=="initialize": result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif method=="session/new":
  assert os.path.isabs(r["params"]["cwd"])
  result={"sessionId":"fixture","configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"adaptive","options":[{"value":"adaptive","name":"Adaptive"}]},{"id":"thought_level","name":"Thinking","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}]}
 elif method=="session/delete":
  assert r["params"]["sessionId"]=="fixture"
  open(os.environ["GODDARD_DEVIN_PROBE_TRACE"],"w").write("deleted")
 else: continue
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "devin", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
	probe := func() providers.Probe {
		t.Helper()
		data, err := b.Handle(context.Background(), transport.Request{Command: command}, "")
		if err != nil {
			t.Fatal(err)
		}
		var response struct {
			Payload struct {
				Probe providers.Probe `json:"probe"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(data, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 1 || !got.Models[0].IsDefault || len(got.Models[0].ReasoningEfforts) != 2 || got.Models[0].DefaultReasoningEffort == nil || *got.Models[0].DefaultReasoningEffort != "high" {
		t.Fatalf("live: %+v", got.Models)
	}
	marker, err := os.ReadFile(trace)
	if err != nil || string(marker) != "deleted" {
		t.Fatalf("temporary provider session not deleted: %v", err)
	}
	if err = os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "adaptive" {
		t.Fatalf("fallback: %+v", got.Models)
	}
}

func TestDevinCatalogCancellationStopsACPAndSkipsFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "devin")
	trace := filepath.Join(dir, "fallback")
	program := "#!/bin/sh\nif [ \"$1\" = acp ]; then exec sleep 30; fi\nprintf yes > \"$DEVIN_TEST_FALLBACK\"\n"
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverDevinModels(ctx, binary, nil, []string{"DEVIN_TEST_FALLBACK=" + trace}, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancellation: %+v", got)
	}
	if _, err := os.Stat(trace); !os.IsNotExist(err) {
		t.Fatalf("fallback executed after cancellation: %v", err)
	}
}

func TestDevinFallbackParsesFamilies(t *testing.T) {
	models := providers.ParseDevinListing([]byte(`{"default":"model","families":[{"family_label":"Frontier","variants":[{"id":"model","reasoningEfforts":["low","high"],"defaultEffort":"high"}]}]}`), nil)
	if len(models) != 1 || !models[0].IsDefault || models[0].SubProvider == nil || *models[0].SubProvider != "Frontier" || models[0].DefaultReasoningEffort == nil || !strings.EqualFold(*models[0].DefaultReasoningEffort, "high") {
		t.Fatalf("models: %+v", models)
	}
}
