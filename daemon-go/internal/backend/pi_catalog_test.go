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

func TestPiCatalogDialectAndFallback(t *testing.T) {
	for _, dialect := range []string{"pi", "ohMyPi"} {
		t.Run(dialect, func(t *testing.T) {
			dir := t.TempDir()
			binary := filepath.Join(dir, "provider")
			write := func(body string) {
				t.Helper()
				if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
					t.Fatal(err)
				}
			}
			check := `case "$*" in *--no-prompt-templates*--no-context-files*) ;; *) exit 1;; esac; test "$PI_SKIP_VERSION_CHECK" = 1 || exit 2`
			if dialect == "ohMyPi" {
				check = `case "$*" in *--no-rules*--no-extensions*) ;; *) exit 1;; esac`
			}
			write(check + `
while IFS= read -r request; do case "$request" in
 *waku-models*) printf '%s\n' '{"id":"waku-models","success":true,"data":{"models":[{"provider":"vendor","id":"model","reasoning":true,"thinking":{"efforts":["high"]}}]}}' ;;
 *waku-state*) printf '%s\n' '{"id":"waku-state","success":true,"data":{"model":{"provider":"vendor","id":"model"},"thinkingLevel":"high"}}' ;;
esac; done`)
			b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
			command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": dialect, "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
			if len(got.Models) != 1 || !got.Models[0].IsDefault || got.Models[0].DefaultReasoningEffort == nil || *got.Models[0].DefaultReasoningEffort != "high" {
				t.Fatalf("live: %+v", got.Models)
			}
			write(`exit 1`)
			got = probe()
			if len(got.Models) != 1 || got.Models[0].ID != "vendor/model" {
				t.Fatalf("fallback: %+v", got.Models)
			}
		})
	}
}

func TestPiCatalogCancellationStopsChild(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "provider")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	if got := discoverPiModels(ctx, binary, "pi", nil, nil, nil); len(got) != 0 || time.Since(start) > 5*time.Second {
		t.Fatalf("cancellation: %+v", got)
	}
}
