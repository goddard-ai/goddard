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

func TestAntigravityLiveCatalogAndCacheFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "agy")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`printf 'gemini-3.1-pro-high\tGemini 3.1 Pro (High)\ngemini-3.1-pro-low\tGemini 3.1 Pro (Low)\nclaude-opus-4-6-thinking\tClaude (Thinking)\n'; exit 3`)
	tr := func(key string) string {
		return map[string]string{"model_option.low": "Low", "model_option.high": "High"}[key]
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir, Translate: tr}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "antigravity", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
		if err := json.Unmarshal(data, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 2 || got.Models[0].ID != "gemini-3.1-pro" || got.Models[0].Name != "Gemini 3.1 Pro" || len(got.Models[0].ReasoningEfforts) != 2 {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`printf 'no catalog\n'`)
	fallback := probe()
	if len(fallback.Models) != 2 || fallback.Models[0].ID != got.Models[0].ID {
		t.Fatalf("fallback: %+v", fallback.Models)
	}
	cached, ok := providers.CachedModels(dir, "antigravity")
	if !ok || len(cached) != 2 {
		t.Fatal("successful discovery was not retained")
	}
}

func TestAntigravityCatalogBoundsAndCancellation(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "agy")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nyes x\n"), 0700); err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	if models := discoverAntigravityModels(context.Background(), binary, nil, nil); len(models) != 0 || time.Since(start) > 3*time.Second {
		t.Fatal("oversized output did not stop promptly")
	}
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nsleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start = time.Now()
	if models := discoverAntigravityModels(ctx, binary, nil, nil); len(models) != 0 || time.Since(start) > 3*time.Second {
		t.Fatal("cancelled catalog did not stop promptly")
	}
}

func TestFxLiveCatalogDefaultAndCacheFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "fx")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`case "$1" in models) printf '%s' '{"ids":["openai/gpt-5.3-codex","vendor/model-2-high","vendor/model-2-low"]}' ;; status) printf '%s' '{"model":"openai/gpt-5.3-codex"}' ;; esac`)
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir, Translate: func(key string) string { return key }}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "fx", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
		if err := json.Unmarshal(data, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 2 || got.Models[0].Name != "GPT-5.3-Codex" || !got.Models[0].IsDefault || got.Models[0].SubProvider == nil || *got.Models[0].SubProvider != "Openai" || got.Models[1].ID != "vendor/model-2" {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`printf '{'`)
	if cached := probe(); len(cached.Models) != 2 || cached.Models[0].ID != got.Models[0].ID {
		t.Fatalf("fallback: %+v", cached.Models)
	}
}

func TestFxStatusCancellationRetainsListedModels(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "fx")
	marker := filepath.Join(dir, "status-started")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\ncase \"$1\" in models) printf '%s' '{\"ids\":[\"vendor/model-2\"]}' ;; status) : > \"$GODDARD_FX_TEST_MARKER\"; exec sleep 30 ;; esac\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	result := make(chan []providers.Model, 1)
	go func() { result <- discoverFxModels(ctx, binary, nil, []string{"GODDARD_FX_TEST_MARKER=" + marker}) }()
	deadline := time.NewTimer(5 * time.Second)
	defer deadline.Stop()
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case models := <-result:
			t.Fatalf("discovery ended before status began: %+v", models)
		case <-deadline.C:
			t.Fatal("status did not start")
		case <-ticker.C:
			if _, err := os.Stat(marker); err == nil {
				cancel()
				select {
				case models := <-result:
					if len(models) != 1 || models[0].ID != "vendor/model-2" || models[0].IsDefault {
						t.Fatalf("cancelled status: %+v", models)
					}
				case <-time.After(3 * time.Second):
					t.Fatal("cancelled status did not stop promptly")
				}
				return
			}
		}
	}
}

func TestKimiLiveCatalogAndCachedFallback(t *testing.T) {
	dir := t.TempDir()
	binary := filepath.Join(dir, "kimi")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(`case "$*" in *--json*) printf '%s' '{"models":{"kimi/k3":{"displayName":"Kimi K3","supportEfforts":["low","high"],"defaultEffort":"high"}}}' ;; *) printf '\033[32mDefault model: kimi/k3\033[0m\n' ;; esac`)
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "kimi", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
		if err := json.Unmarshal(data, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 1 || !got.Models[0].IsDefault || got.Models[0].Name != "Kimi K3" || len(got.Models[0].ReasoningEfforts) != 2 || *got.Models[0].DefaultReasoningEffort != "high" {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`printf '{'`)
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "kimi/k3" {
		t.Fatalf("fallback: %+v", got.Models)
	}
}

func TestGrokLiveCatalogAndCachedFallback(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("GROK_HOME", dir)
	binary := filepath.Join(dir, "grok")
	write := func(body string) {
		t.Helper()
		if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(dir, "models_cache.json"), []byte(`{"models":{"grok-4.6":{"reasoning_efforts":[{"value":"low"},{"value":"turbo","default":true}]}}}`), 0600); err != nil {
		t.Fatal(err)
	}
	write(`printf 'Default model: grok-4.6\nAvailable models:\n* grok-4.6 (default)\n' >&2`)
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: dir}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "grok", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
		if err := json.Unmarshal(data, &response); err != nil {
			t.Fatal(err)
		}
		return response.Payload.Probe
	}
	got := probe()
	if len(got.Models) != 1 || !got.Models[0].IsDefault || len(got.Models[0].ReasoningEfforts) != 2 || got.Models[0].DefaultReasoningEffort == nil || *got.Models[0].DefaultReasoningEffort != "turbo" {
		t.Fatalf("live: %+v", got.Models)
	}
	write(`printf 'no listing\n'`)
	got = probe()
	if len(got.Models) != 1 || got.Models[0].ID != "grok-4.6" || len(got.Models[0].ReasoningEfforts) != 2 {
		t.Fatalf("fallback: %+v", got.Models)
	}
}
