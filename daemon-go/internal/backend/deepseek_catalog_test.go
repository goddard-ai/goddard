//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const deepSeekFixture = `#!/usr/bin/env python3
import http.server,json,os,sys,time
if sys.argv[1:]==["web","--help"]:
 print("--no-open");sys.exit(0)
assert sys.argv[1:]==["web","--host","127.0.0.1","--port","0","--no-open"]
class Peer(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args): pass
 def do_POST(self):
  request=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
  assert request["type"]=="client-request" and request["payload"]=={}
  method=request["method"]; assert self.path=="/api/"+method
  mode=os.environ.get("DEEPSEEK_FIXTURE_MODE","")
  if method=="llm.models": value={"groups":[{"id":"provider","name":"Vendor","models":[{"id":"model-1","name":"Model One","reasoning":{"efforts":[{"id":"low","name":"Quick","description":"Fast"},{"id":"high","name":"Deep"}],"defaultEffort":"high"}},{"id":"model-2"}]}]}
  elif method=="agentPreset.list": value={"presets":[{"id":"standard","name":"Standard","isDefault":True},{"id":"custom","trust":"user","description":"Custom agent"},{"id":"broken","broken":None}]}
  else: raise AssertionError(method)
  if mode=="empty-presets" and method=="agentPreset.list": value={"presets":[]}
  if mode=="hang" and method=="llm.models": time.sleep(30)
  result={"ok":False,"error":{"code":"fixture","message":"failed"}} if mode==method else {"ok":True,"value":value}
  body=json.dumps({"type":"server-response","rpcId":request["rpcId"],"result":result}).encode()
  self.send_response(200);self.send_header("Content-Type","application/json");self.send_header("Content-Length",str(len(body)));self.end_headers();self.wfile.write(body)
server=http.server.ThreadingHTTPServer(("127.0.0.1",0),Peer)
print("dsh web: http://127.0.0.1:%d" % server.server_port,flush=True)
server.serve_forever()
`

func deepSeekFixtureBinary(t *testing.T) string {
	t.Helper()
	binary := filepath.Join(t.TempDir(), "dsh")
	if err := os.WriteFile(binary, []byte(deepSeekFixture), 0700); err != nil {
		t.Fatal(err)
	}
	return binary
}

func TestDeepSeekCatalogRequestAndIndependentFallbacks(t *testing.T) {
	binary := deepSeekFixtureBinary(t)
	cache := t.TempDir()
	b := FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: cache}}
	command, _ := json.Marshal(map[string]any{"type": "probeProvider", "provider": "deepSeek", "binaryOverride": binary, "discoverModels": true, "probeVersion": false})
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
	if len(got.Models) != 2 || got.Models[0].ID != "provider/model-1" || len(got.Models[0].ReasoningEfforts) != 2 || len(got.AgentPresets) != 2 || !got.AgentPresets[1].IsCustom {
		t.Fatalf("live: %+v", got)
	}
	t.Setenv("DEEPSEEK_FIXTURE_MODE", "llm.models")
	got = probe()
	if len(got.Models) != 2 || got.Models[0].ID != "provider/model-1" || len(got.AgentPresets) != 2 {
		t.Fatalf("cached models: %+v", got)
	}
	t.Setenv("DEEPSEEK_FIXTURE_MODE", "empty-presets")
	got = probe()
	if len(got.AgentPresets) != 0 {
		t.Fatalf("empty roster: %+v", got.AgentPresets)
	}
	t.Setenv("DEEPSEEK_FIXTURE_MODE", "agentPreset.list")
	got = probe()
	if len(got.Models) != 2 || len(got.AgentPresets) != 4 || got.AgentPresets[0].ID != "standard" {
		t.Fatalf("fallback presets: %+v", got)
	}
}

func TestDeepSeekCatalogMatchesRust(t *testing.T) {
	oracle := os.Getenv("GODDARD_CATALOG_ORACLE")
	if oracle == "" {
		t.Skip("set GODDARD_CATALOG_ORACLE to Rust oracle")
	}
	binary := deepSeekFixtureBinary(t)
	dir := t.TempDir()
	output := filepath.Join(dir, "out.json")
	request := filepath.Join(dir, "request.json")
	raw, _ := json.Marshal(map[string]string{"provider": "deepSeek", "binary": binary, "output": output})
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
	models, presets := discoverDeepSeekCatalog(context.Background(), binary, nil, nil)
	models = providers.FoldDiscoveredModels(models, nil)
	goRaw, _ := json.Marshal(map[string]any{"models": models, "presets": presets})
	var actual any
	_ = json.Unmarshal(goRaw, &actual)
	if !reflect.DeepEqual(actual, rust) {
		t.Fatalf("Go %s\nRust %s", goRaw, rustRaw)
	}
}

func TestDeepSeekCatalogCancellation(t *testing.T) {
	binary := filepath.Join(t.TempDir(), "dsh")
	if err := os.WriteFile(binary, []byte("#!/bin/sh\nexec sleep 30\n"), 0700); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start := time.Now()
	models, presets := discoverDeepSeekCatalog(ctx, binary, nil, nil)
	if len(models) != 0 || presets != nil || time.Since(start) > 5*time.Second {
		t.Fatal("cancelled host did not stop")
	}
}

func TestDeepSeekCatalogCancellationDuringRPC(t *testing.T) {
	binary := deepSeekFixtureBinary(t)
	t.Setenv("DEEPSEEK_FIXTURE_MODE", "hang")
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	start := time.Now()
	models, presets := discoverDeepSeekCatalog(ctx, binary, nil, nil)
	if len(models) != 0 || presets != nil || time.Since(start) > 6*time.Second {
		t.Fatal("cancelled RPC did not stop its host")
	}
}
