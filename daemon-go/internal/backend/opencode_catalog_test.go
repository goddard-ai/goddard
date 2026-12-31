//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestOpenCodeCatalogRegisteredServiceAndRust(t *testing.T) {
	state := t.TempDir()
	t.Setenv("XDG_STATE_HOME", state)
	dir := filepath.Join(state, "opencode")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	var calls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user, password, ok := r.BasicAuth()
		if !ok || user != "opencode" || password != "synthetic-password" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		calls.Add(1)
		switch r.URL.Path {
		case "/api/info":
			_ = json.NewEncoder(w).Encode(map[string]any{"pid": 1234, "version": "fixture-build"})
		case "/api/model":
			_ = json.NewEncoder(w).Encode(map[string]any{"data": []any{map[string]any{"id": "model-1", "modelID": "native-1", "providerID": "openai", "name": "Model One", "status": "active", "enabled": true, "limit": map[string]any{"context": 1000, "output": 100}, "variants": []any{map[string]any{"id": "low"}, map[string]any{"id": "high"}, map[string]any{"id": "thinking"}}}, map[string]any{"id": "hidden", "modelID": "hidden", "providerID": "openai", "name": "Hidden", "status": "active", "enabled": false, "limit": map[string]any{"context": 1000, "output": 100}}}})
		case "/api/agent":
			_ = json.NewEncoder(w).Encode(map[string]any{"data": []any{map[string]any{"id": "build", "name": "Build", "mode": "primary", "hidden": false}, map[string]any{"id": "review", "name": " Review ", "description": " Review changes ", "mode": "all", "hidden": false}, map[string]any{"id": "child", "name": "Child", "mode": "subagent", "hidden": false}}})
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer server.Close()
	registration := func(pid int) {
		t.Helper()
		raw, _ := json.Marshal(map[string]any{"id": "fixture", "url": server.URL, "pid": pid, "version": "fixture-build", "password": "synthetic-password"})
		if err := os.WriteFile(filepath.Join(dir, "service.json"), raw, 0600); err != nil {
			t.Fatal(err)
		}
	}
	registration(1234)
	binary := filepath.Join(state, "provider-bin")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	tr := func(key string) string {
		if v, ok := map[string]string{"model_option.low": "Low", "model_option.high": "High"}[key]; ok {
			return v
		}
		return key
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: filepath.Join(state, "cache"), Translate: tr}}
	probe := func(provider string) providers.Probe {
		t.Helper()
		command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": provider, "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
	got := probe("openCode2")
	if got.Provider != "openCode" || len(got.Models) != 1 || got.Models[0].ID != "openai/model-1" || got.Models[0].DefaultReasoningEffort == nil || *got.Models[0].DefaultReasoningEffort != "high" || len(got.AgentPresets) != 2 || !got.AgentPresets[0].IsDefault {
		t.Fatalf("catalog: %+v", got)
	}
	if oracle := os.Getenv("GODDARD_CATALOG_ORACLE"); oracle != "" {
		output, request := filepath.Join(state, "out.json"), filepath.Join(state, "request.json")
		raw, _ := json.Marshal(map[string]string{"provider": "openCode", "binary": binary, "output": output})
		if err := os.WriteFile(request, raw, 0600); err != nil {
			t.Fatal(err)
		}
		cmd := exec.CommandContext(t.Context(), oracle, "--exact", "model_catalog::tests::go_catalog_discovery_oracle")
		cmd.Env = append(os.Environ(), "GODDARD_GO_CATALOG_ORACLE_REQUEST="+request)
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("oracle: %v %s", err, out)
		}
		rustRaw, err := os.ReadFile(output)
		if err != nil {
			t.Fatal(err)
		}
		var rust any
		if err = json.Unmarshal(rustRaw, &rust); err != nil {
			t.Fatal(err)
		}
		goRaw, _ := json.Marshal(map[string]any{"models": got.Models, "presets": got.AgentPresets})
		var actual any
		_ = json.Unmarshal(goRaw, &actual)
		if !reflect.DeepEqual(actual, rust) {
			t.Fatalf("Go %s\nRust %s", goRaw, rustRaw)
		}
	}
	before := calls.Load()
	registration(1235)
	got = probe("openCode")
	if calls.Load() != before+1 || len(got.Models) != 1 || len(got.AgentPresets) != 0 {
		t.Fatalf("stale registration did not use cache: %+v", got)
	}
}

func TestOpenCodeCatalogDoesNotStartMissingService(t *testing.T) {
	root := t.TempDir()
	t.Setenv("XDG_STATE_HOME", root)
	marker := filepath.Join(root, "spawned")
	binary := filepath.Join(root, "provider")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\ntouch "+marker+"\n"), 0700); err != nil {
		t.Fatal(err)
	}
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: root}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "openCode", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
	if _, err := b.Handle(context.Background(), transport.Request{Command: command}, ""); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("discovery started the service")
	}
}

func TestOpenCodeRegistrationChannelFallbackAndNoRedirect(t *testing.T) {
	root := t.TempDir()
	t.Setenv("XDG_STATE_HOME", root)
	dir := filepath.Join(root, "opencode")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	var redirected atomic.Int32
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { redirected.Add(1); w.WriteHeader(http.StatusOK) }))
	defer target.Close()
	source := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { http.Redirect(w, r, target.URL, http.StatusFound) }))
	defer source.Close()
	if err := os.WriteFile(filepath.Join(dir, "service.json"), []byte("{"), 0600); err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(map[string]any{"id": "channel", "url": source.URL, "pid": 1, "password": "synthetic-password"})
	if err := os.WriteFile(filepath.Join(dir, "service-beta.json"), raw, 0600); err != nil {
		t.Fatal(err)
	}
	reg := providers.ReadOpenCodeRegistration()
	if reg == nil || reg.ID == nil || *reg.ID != "channel" {
		t.Fatal("valid channel registration was not selected")
	}
	models, presets := discoverOpenCodeCatalog(context.Background(), nil)
	if len(models) != 0 || presets != nil || redirected.Load() != 0 {
		t.Fatal("catalog followed a service redirect")
	}
}

func TestOpenCodeSlashServiceLaunch(t *testing.T) {
	state := t.TempDir()
	t.Setenv("XDG_STATE_HOME", state)
	dir := filepath.Join(state, "opencode")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/api/info":
			_, _ = w.Write([]byte(`{"pid":1234,"version":"test"}`))
		case "/api/command":
			_, _ = w.Write([]byte(`{"data":[{"name":"remote"}]}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer server.Close()
	registration, _ := json.Marshal(map[string]any{"id": "fixture", "url": server.URL, "pid": 1234, "version": "test", "password": "fixture-only"})
	if err := os.WriteFile(filepath.Join(dir, "candidate"), registration, 0600); err != nil {
		t.Fatal(err)
	}
	binary := filepath.Join(state, "fixture-bin")
	script := `#!/bin/sh
if [ "$1" = "--version" ]; then echo "$FIXTURE_VERSION";exit;fi
[ "$*" = "serve --service" ] || exit 1
cd "$XDG_STATE_HOME/opencode" || exit 1
echo launch >> calls
mv candidate service.json
`
	if err := os.WriteFile(binary, []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	b := &FixtureProviderProbeBackend{Config: providers.FastProbeConfig{Environment: providers.CurrentSearchEnvironment()}}
	t.Setenv("FIXTURE_VERSION", "1.18.32")
	if got := b.slashCatalog(t.Context(), "openCode", state, &binary); len(got) != 0 {
		t.Fatal(got)
	}
	if _, err := os.Stat(filepath.Join(dir, "calls")); !os.IsNotExist(err) {
		t.Fatal("launched legacy server")
	}
	t.Setenv("FIXTURE_VERSION", "opencode v2.0.22")
	replies := make(chan []slashCommand, 2)
	for range 2 {
		go func() { replies <- b.slashCatalog(t.Context(), "openCode", state, &binary) }()
	}
	for range 2 {
		if got := <-replies; len(got) != 1 || got[0].Name != "remote" {
			t.Fatal(got)
		}
	}
	if data, err := os.ReadFile(filepath.Join(dir, "calls")); err != nil || string(data) != "launch\n" {
		t.Fatal(string(data), err)
	}
}
