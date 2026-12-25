//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestDroidCatalogRequestAndCache(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "droid")
	trace := filepath.Join(dir, "closed")
	t.Setenv("DROID_CATALOG_TRACE", trace)
	program := `#!/usr/bin/env python3
import json,os,sys,uuid
assert sys.argv[1:]==["exec","--output-format","acp"]
for line in sys.stdin:
 r=json.loads(line); method=r["method"]; p=r["params"]; result={}
 if method=="initialize": result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif method=="session/new":
  uuid.UUID(p["_meta"]["sessionId"]); result={"sessionId":"fixture","models":{"currentModelId":"model-1","availableModels":[{"modelId":"model-1","name":"Model One"}]}}
 elif method=="session/set_config_option": assert p["sessionId"]=="fixture" and p["configId"]=="model" and p["value"]=="model-1"
 elif method=="session/resume": result={"configOptions":[{"category":"thought_level","currentValue":"high","options":[{"value":"low","name":"Quick"},{"value":"high","name":"Deep"}]}]}
 elif method=="session/close": open(os.environ["DROID_CATALOG_TRACE"],"w").write("closed")
 else: raise AssertionError(method)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, err := json.Marshal(map[string]any{"type": "probeProvider", "provider": "droid", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
	if err != nil {
		t.Fatal(err)
	}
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
	if len(got.Models) != 1 || got.Models[0].ID != "model-1" || !got.Models[0].IsDefault || len(got.Models[0].ReasoningEfforts) != 2 || got.Models[0].ReasoningEfforts[1].Label != "Deep" || got.Models[0].DefaultReasoningEffort == nil || *got.Models[0].DefaultReasoningEffort != "high" {
		t.Fatalf("live: %+v", got.Models)
	}
	if data, err := os.ReadFile(trace); err != nil || string(data) != "closed" {
		t.Fatalf("temporary session not closed: %v", err)
	}
	if err = os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "model-1" {
		t.Fatalf("cached: %+v", got.Models)
	}
}

func TestDroidCatalogCancellation(t *testing.T) {
	binary := filepath.Join(t.TempDir(), "droid")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverDroidModels(ctx, binary, nil, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancelled catalog: %+v", got)
	}
}
