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

func TestCursorCatalogCancellationSkipsFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "cursor")
	trace := filepath.Join(dir, "fallback")
	program := "#!/bin/sh\nif [ \"$1\" = acp ]; then exec sleep 30; fi\nprintf yes > \"$CURSOR_TEST_FALLBACK\"\n"
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverCursorModels(ctx, binary, nil, []string{"CURSOR_TEST_FALLBACK=" + trace}, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancellation: %+v", got)
	}
	if _, err := os.Stat(trace); !os.IsNotExist(err) {
		t.Fatalf("fallback executed after cancellation: %v", err)
	}
}

func TestCursorCatalogHandshakeAndCachedFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "cursor")
	program := `#!/usr/bin/env python3
import json, sys
assert sys.argv[1:] == ["acp"]
for line in sys.stdin:
 r=json.loads(line)
 if r["method"]=="initialize":
  assert r["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"] is True
  result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif r["method"]=="cursor/list_available_models":
  result={"models":[{"value":"model-1","name":"Model One","configOptions":[{"id":"fast","category":"model_config","currentValue":True}]}]}
 else: raise AssertionError(r)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, err := json.Marshal(map[string]any{"type": "probeProvider", "provider": "cursor", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
	if len(got.Models) != 1 || got.Models[0].ID != "model-1" || got.Models[0].DefaultServiceTier == nil || *got.Models[0].DefaultServiceTier != "fast" {
		t.Fatalf("ACP model: %+v", got.Models)
	}
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "model-1" {
		t.Fatalf("cached model: %+v", got.Models)
	}
}
