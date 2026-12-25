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

func TestClaudeInitializationAndCatalogFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "claude")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`test "$ENABLE_CLAUDEAI_MCP_SERVERS" = false || exit 1
case "$*" in *--no-session-persistence*--strict-mcp-config*--setting-sources\ user*) ;; *) exit 2;; esac
read -r request
case "$request" in *waku-initialize-catalog*) ;; *) exit 3;; esac
printf '%s\n' 'startup noise' '{"Type":"control_response","response":{"request_id":"waku-initialize-catalog"}}' '{"type":"control_response","response":{"request_id":"foreign"}}' '{"type":"control_response","response":{"request_id":"waku-initialize-catalog","response":{"models":[{"value":"opus","displayName":"Opus","description":"Opus 5.5 model","supportedEffortLevels":["medium","xhigh"]}]}}}'
sleep 30`)
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "claude", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
	if len(got.Models) != 1 || got.Models[0].Name != "Opus 5.5" || len(got.Models[0].ReasoningEfforts) != 3 {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`exit 1`)
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "opus" {
		t.Fatalf("fallback: %+v", got.Models)
	}
}

func TestClaudeInitializationFiltersLargeLinesAndHonorsCancellation(t *testing.T) {
	line := strings.Repeat("x", 4*1024*1024+10) + "\n" + `{"type":"control_response","response":{"request_id":"waku-initialize-catalog","response":{"models":[]}}}` + "\n"
	if got := readClaudeInitialization(strings.NewReader(line)); !strings.Contains(string(got), "waku-initialize-catalog") {
		t.Fatal("missed valid response after oversized line")
	}
	dir := t.TempDir()
	binary := filepath.Join(dir, "claude")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if models := discoverClaudeModels(ctx, binary, nil, nil, nil); len(models) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancellation: %+v", models)
	}
}
