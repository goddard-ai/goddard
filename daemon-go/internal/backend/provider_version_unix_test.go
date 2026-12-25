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

func TestFixtureProviderVersionAndTimeout(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "provider")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`test "$1" = --version || exit 1; printf 'provider v2.3.4\n' >&2; exit 2`)
	if err := os.WriteFile(filepath.Join(dir, "codex.json"), []byte(`[{"id":"cached-only","name":"Cached"}]`), 0600); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	request := func(version bool) transport.Request {
		raw, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "codex", "binaryOverride": binary, "discoverModels": false, "probeVersion": version})
		return transport.Request{Command: raw}
	}
	response, err := b.Handle(context.Background(), request(true), "")
	if err != nil {
		t.Fatal(err)
	}
	var decoded struct {
		Payload struct {
			Version *string         `json:"version"`
			Probe   providers.Probe `json:"probe"`
		} `json:"payload"`
	}
	if err := json.Unmarshal(response, &decoded); err != nil || decoded.Payload.Version == nil || *decoded.Payload.Version != "2.3.4" {
		t.Fatalf("version response %s: %v", response, err)
	}
	for _, model := range decoded.Payload.Probe.Models {
		if model.ID == "cached-only" {
			t.Fatal("live version probe used the cached model catalog")
		}
	}
	fast, err := b.Handle(context.Background(), request(false), "")
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(fast, &decoded); err != nil || len(decoded.Payload.Probe.Models) != 1 || decoded.Payload.Probe.Models[0].ID != "cached-only" {
		t.Fatalf("fast probe did not use the cache: %s %v", fast, err)
	}
	marker := filepath.Join(dir, "descendant-ran")
	write(`(sleep 1; printf leaked > "$MARKER") & wait`)
	t.Setenv("MARKER", marker)
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := probeProviderVersion(ctx, binary, nil, nil); got != nil || time.Since(start) > 2*time.Second {
		t.Fatalf("timed out probe returned %v after %v", got, time.Since(start))
	}
	time.Sleep(1200 * time.Millisecond)
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatalf("probe descendant survived cancellation: %v", err)
	}
	write(`printf '%s\n' 'warning'; printf '%s\n' 'version 9.9.9' >&2`)
	if got := probeProviderVersion(context.Background(), binary, nil, nil); got != nil {
		t.Fatalf("ignored first output line: %s", *got)
	}
	write(`printf 'tool v5.6'; head -c 200000 /dev/zero | tr '\000' x; printf '1.0\n'`)
	if got := probeProviderVersion(context.Background(), binary, nil, nil); got == nil || !strings.HasPrefix(*got, "5.6") || len(*got) > providerVersionOutputLimit {
		t.Fatalf("unbounded or missing prefix: %v", got)
	}
}
