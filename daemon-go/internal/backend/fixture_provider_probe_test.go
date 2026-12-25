package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestFixtureProviderProbeFencesUnsupportedRequests(t *testing.T) {
	root := t.TempDir()
	binary := filepath.Join(root, "provider")
	if err := os.WriteFile(binary, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: root}}
	request := func(override any, discover, version bool) transport.Request {
		encoded, err := json.Marshal(map[string]any{"type": "probeProvider", "provider": "copilot", "binaryOverride": override, "discoverModels": discover, "probeVersion": version})
		if err != nil {
			t.Fatal(err)
		}
		return transport.Request{Command: encoded}
	}
	response, err := b.Handle(context.Background(), request(binary, false, false), "")
	if err != nil {
		t.Fatal(err)
	}
	var result struct {
		Payload struct {
			Probe providers.Probe `json:"probe"`
		} `json:"payload"`
	}
	if err := json.Unmarshal(response, &result); err != nil || !result.Payload.Probe.Installed || result.Payload.Probe.Path == nil || *result.Payload.Probe.Path != binary {
		t.Fatalf("probe response %s: %v", response, err)
	}
	unsupported := []transport.Request{{Command: json.RawMessage(`{"type":"probeProvider","provider":"muse","binaryOverride":"/fixture","discoverModels":true,"probeVersion":false}`)}, request(nil, false, false), request("codex", false, false), {Command: json.RawMessage(`{"type":"probeProvider","provider":"codex","binaryOverride":null,"discoverModels":false}`)}}
	if !providerVersionSupported() {
		unsupported = append(unsupported, request(binary, false, true))
	}
	for _, req := range unsupported {
		if _, err := b.Handle(context.Background(), req, ""); err == nil {
			t.Fatalf("unsupported probe accepted: %s", req.Command)
		}
	}
	if _, err := b.Handle(context.Background(), request(binary, false, false), "agent"); err == nil {
		t.Fatal("agent credential accepted")
	}
}
