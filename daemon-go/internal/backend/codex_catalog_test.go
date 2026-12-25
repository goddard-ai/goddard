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

func TestCodexCatalogPaginationAndFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "codex")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`test "$*" = 'app-server --listen stdio://' || exit 1
while IFS= read -r request; do
case "$request" in
 *'"method":"initialize"'*) printf '%s\n' '{"id":0,"result":{}}' ;;
 *'"id":1'*'"method":"model/list"'*) printf '%s\n' '{"id":1,"result":{"data":[{"model":"gpt-5.6-luna","displayName":"gpt-5.6-luna"}],"nextCursor":"next"}}' ;;
 *'"id":2'*'"method":"model/list"'*) case "$request" in *'"cursor":"next"'*) printf '%s\n' '{"id":2,"result":{"data":[{"model":"test-model"}]}}' ;; *) exit 3;; esac ;;
esac
done`)
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "codex", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
	probe := func() providers.Probe {
		t.Helper()
		data, err := b.Handle(context.Background(), transport.Request{Command: command}, "")
		if err != nil {
			t.Fatal(err)
		}
		var result struct {
			Payload struct {
				Probe providers.Probe `json:"probe"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(data, &result); err != nil {
			t.Fatal(err)
		}
		return result.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 2 || got.Models[0].Name != "GPT-5.6-Luna" || got.Models[1].ID != "test-model" {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`exit 1`)
	got = probe()
	if len(got.Models) != 2 || got.Models[0].ID != "gpt-5.6-luna" {
		t.Fatalf("fallback: %+v", got.Models)
	}
}

func TestCodexCatalogCancellationStopsChild(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "codex")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverCodexModels(ctx, binary, nil, nil, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancellation: %+v", got)
	}
}

func TestCodexCatalogCancellationInterruptsBlockedCursorWrite(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "codex")
	program := `#!/usr/bin/env python3
import json, sys, time
for line in sys.stdin:
    request = json.loads(line)
    if request.get("method") == "initialize":
        print(json.dumps({"id": 0, "result": {}}), flush=True)
    elif request.get("method") == "model/list":
        print(json.dumps({"id": 1, "result": {"data": [], "nextCursor": "x" * 524288}}), flush=True)
        time.sleep(30)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 300*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverCodexModels(ctx, binary, nil, nil, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("blocked write: %+v", got)
	}
}

func TestCodexCatalogStopsAtPageLimit(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "codex")
	program := `#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if request.get("method") == "initialize":
        print(json.dumps({"id": 0, "result": {}}), flush=True)
    elif request.get("method") == "model/list":
        print(json.dumps({"id": request["id"], "result": {"data": [{"model": "model-" + str(request["id"])}], "nextCursor": "same"}}), flush=True)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	got := discoverCodexModels(context.Background(), binary, nil, nil, nil)
	if len(got) != 32 || got[31].ID != "model-32" {
		t.Fatalf("page limit: %+v", got)
	}
}
