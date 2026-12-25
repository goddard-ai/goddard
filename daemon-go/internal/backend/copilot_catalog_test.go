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

func TestCopilotCatalogRequestAndFailureFallback(t *testing.T) {
	root := t.TempDir()
	binary := filepath.Join(root, "copilot")
	trace := filepath.Join(root, "shutdown")
	t.Setenv("COPILOT_TEST_TRACE", trace)
	program := `#!/usr/bin/env python3
import json,os,sys
assert sys.argv[1:]==["--server","--stdio","--no-auto-update"]
while True:
 headers={}
 while True:
  line=sys.stdin.buffer.readline()
  if not line: sys.exit(0)
  if line in (b"\r\n",b"\n"): break
  k,v=line.decode().split(":",1);headers[k.lower()]=v.strip()
 req=json.loads(sys.stdin.buffer.read(int(headers["content-length"])));method=req["method"]
 if method=="connect":
  assert req["params"]["supportedTaskKinds"]==["agent","client","shell"]
  result={"ok":True,"protocolVersion":3,"version":"fixture"}
 elif method=="models.list": result={"models":[{"id":"model-1","name":"Model One","capabilities":{},"supportedReasoningEfforts":["low","high"],"defaultReasoningEffort":"high","supportedContextTiers":["long_context"]}]}
 elif method=="runtime.shutdown": open(os.environ["COPILOT_TEST_TRACE"],"w").write("shutdown");result={}
 else: raise AssertionError(method)
 if method=="models.list" and os.environ.get("COPILOT_TEST_BAD"): result["models"][0]["billing"]="invalid"
 raw=json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}).encode();sys.stdout.buffer.write(("Content-Length: %d\r\n\r\n"%len(raw)).encode()+raw);sys.stdout.buffer.flush()
 if method=="runtime.shutdown": break
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: root}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "copilot", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
	if len(got.Models) != 2 || got.Models[0].ID != "auto" || got.Models[1].ID != "model-1" || got.Models[1].DefaultReasoningEffort == nil || *got.Models[1].DefaultReasoningEffort != "high" || len(got.Models[1].ContextWindows) != 1 {
		t.Fatalf("live: %+v", got.Models)
	}
	if data, err := os.ReadFile(trace); err != nil || string(data) != "shutdown" {
		t.Fatalf("runtime shutdown: %v", err)
	}
	t.Setenv("COPILOT_TEST_BAD", "1")
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "auto" {
		t.Fatalf("malformed metadata fallback: %+v", got.Models)
	}
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "auto" {
		t.Fatalf("failure fallback: %+v", got.Models)
	}
}

func TestCopilotCatalogCancellationPreservesCache(t *testing.T) {
	root := t.TempDir()
	binary := filepath.Join(root, "copilot")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	cached := providers.Model{ID: "previous", Name: "Previous", ReasoningEfforts: []providers.ModelOption{}, ServiceTiers: []providers.ModelOption{}, ContextWindows: []providers.ModelOption{}}
	if err := providers.WriteCachedModels(root, "copilot", []providers.Model{cached}); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: root}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "copilot", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, _ = b.Handle(ctx, transport.Request{Command: command}, "")
	if time.Since(start) > 5*time.Second {
		t.Fatal("cancelled probe did not stop")
	}
	got, ok := providers.CachedModels(root, "copilot")
	if !ok || len(got) != 1 || got[0].ID != "previous" {
		t.Fatalf("cancel overwrote cache: %+v", got)
	}
}

func TestCopilotUnsupportedTransportFallsBackWithoutStarting(t *testing.T) {
	root := t.TempDir()
	binary := filepath.Join(root, "copilot")
	marker := filepath.Join(root, "started")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\ntouch "+marker+"\n"), 0700); err != nil {
		t.Fatal(err)
	}
	models := discoverCopilotModels(context.Background(), binary, nil, []string{"COPILOT_SDK_DEFAULT_CONNECTION=inprocess"}, nil)
	if len(models) != 1 || models[0].ID != "auto" {
		t.Fatalf("unsupported transport: %+v", models)
	}
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("unsupported transport started a CLI")
	}
}
