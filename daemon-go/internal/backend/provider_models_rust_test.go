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

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

// The oracle is the waku-drivers lib test binary, built with
// mbx test -p waku-drivers --lib go_catalog_discovery_oracle.
func TestLiveCatalogMatchesRustWithoutSharedCache(t *testing.T) {
	oracle := os.Getenv("GODDARD_CATALOG_ORACLE")
	if oracle == "" {
		t.Skip("set GODDARD_CATALOG_ORACLE to the Rust waku-drivers test binary")
	}
	translate := func(key string) string {
		if value, ok := map[string]string{"model_option.auto": "Auto", "model_option.none": "None", "model_option.minimal": "Minimal", "model_option.low": "Low", "model_option.medium": "Medium", "model_option.high": "High", "model_option.extra_high": "Extra High", "model_option.max": "Max", "model_option.ultra": "Ultra", "model_option.ultracode": "Ultracode", "model_option.fast": "Fast", "model_option.fast_description": "Faster responses at a higher usage rate"}[key]; ok {
			return value
		}
		return key
	}
	cases := []struct{ name, provider, body string }{
		{"agy aliases", "antigravity", `printf 'gemini-3.1-pro-high\tGemini 3.1 Pro (High)\ngemini-3.1-pro-low\tGemini 3.1 Pro (Low)\nclaude-opus-4-6-thinking\tClaude (Thinking)\n'`},
		{"agy dedup and nonzero", "antigravity", `printf 'swe-2-high-fast\tSWE-2 High Fast\nswe-2-low\tSWE-2 Low\nswe-2-low\tDuplicate\n'; exit 2`},
		{"fx default", "fx", `case "$1" in models) printf '%s' '{"ids":["openai/gpt-5.3-codex", "swe-2-high", "swe-2-low", "qwen-max", 7, ""]}' ;; status) printf '%s' '{"model":" openai/gpt-5.3-codex "}' ;; esac`},
		{"fx bad status", "fx", `case "$1" in models) printf '%s' '{"ids":["vendor/model-2", "model-2-fast"]}' ;; status) printf '{' ;; esac`},
		{"fx bad listing", "fx", `printf '{'`},
		{"fx unicode labels", "fx", `case "$1" in models) printf '%s' '{"ids":["ß/ﬃ-model","İ/ΐ-model","ŉ/test"]}' ;; status) printf '{}' ;; esac`},
		{"kimi options and ansi default", "kimi", `case "$*" in *--json*) printf '%s' '{"models":{"kimi/k3":{"displayName":"Kimi K3","supportEfforts":["low","high","turbo"],"defaultEffort":"high"},"import/foo-model":{"model":"foo-2"}," ":{}}}' ;; *) printf '\033[32mDefault model: kimi/k3\033[0m\n' ;; esac`},
		{"copilot modern", "copilot", `exec python3 -c '
import json,sys
assert sys.argv[1:]==["--server","--stdio","--no-auto-update"]
while True:
 headers={}
 while True:
  line=sys.stdin.buffer.readline()
  if not line: sys.exit(0)
  if line in (b"\r\n",b"\n"): break
  k,v=line.decode().split(":",1);headers[k.lower()]=v.strip()
 req=json.loads(sys.stdin.buffer.read(int(headers["content-length"])));method=req["method"]
 if method=="connect": result={"ok":True,"protocolVersion":3,"version":"fixture"}
 elif method=="models.list": result={"models":[{"id":"model-1","name":"Model One","capabilities":{},"supportedReasoningEfforts":["low","high"],"defaultReasoningEffort":"high","supportedContextTiers":["default","long_context"]}]}
 elif method=="runtime.shutdown": result={}
 else: raise AssertionError(method)
 raw=json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}).encode();sys.stdout.buffer.write(("Content-Length: %d\r\n\r\n"%len(raw)).encode()+raw);sys.stdout.buffer.flush()
 if method=="runtime.shutdown": break
'`},
		{"copilot legacy", "copilot", `exec python3 -c '
import json,sys
while True:
 headers={}
 while True:
  line=sys.stdin.buffer.readline()
  if not line: sys.exit(0)
  if line in (b"\r\n",b"\n"): break
  k,v=line.decode().split(":",1);headers[k.lower()]=v.strip()
 req=json.loads(sys.stdin.buffer.read(int(headers["content-length"])));method=req["method"]
 if method=="connect": payload={"error":{"code":-32601,"message":"unknown"}}
 elif method=="ping": payload={"result":{"protocolVersion":3}}
 elif method=="models.list": payload={"result":{"models":[{"id":"auto","name":"Automatic","capabilities":{}},{"id":"custom","name":"Custom","capabilities":{},"supportedReasoningEfforts":["medium","turbo"],"defaultReasoningEffort":"missing"}]}}
 elif method=="runtime.shutdown": payload={"result":{}}
 else: raise AssertionError(method)
 raw=json.dumps({"jsonrpc":"2.0","id":req["id"],**payload}).encode();sys.stdout.buffer.write(("Content-Length: %d\r\n\r\n"%len(raw)).encode()+raw);sys.stdout.buffer.flush()
 if method=="runtime.shutdown": break
'`},
		{"droid per-model efforts", "droid", `exec python3 -c '
import json,sys,uuid
assert sys.argv[1:]==["exec","--output-format","acp"]
selected=None
for line in sys.stdin:
 r=json.loads(line); method=r.get("method"); params=r.get("params",{}); result={}
 if method=="initialize": result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif method=="session/new":
  uuid.UUID(params["_meta"]["sessionId"])
  result={"sessionId":"fixture","models":{"currentModelId":"model-1","availableModels":[7,{"modelId":"auto","name":"Auto"},{"modelId":"model-1","name":" Model One "}]}}
 elif method=="session/set_config_option": selected=params["value"]; assert params["sessionId"]=="fixture" and params["configId"]=="model"
 elif method=="session/resume":
  opts=[{"value":"none","name":"None"}] if selected=="auto" else [{"value":"low","name":"Quick"},{"value":"high","name":"Deep"}]
  result={"configOptions":[{"id":"reasoning_effort","currentValue":"missing","options":opts}]}
 elif method=="session/close":
  print(json.dumps({"jsonrpc":"2.0","id":r["id"],"error":{"code":-32601,"message":"not found"}}),flush=True); continue
 else: raise AssertionError(method)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
'`},
		{"cursor parameterized", "cursor", `exec python3 -c '
import json,sys
for line in sys.stdin:
 r=json.loads(line); method=r.get("method")
 if method=="initialize": result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif method=="cursor/list_available_models": result={"models":[7,{"value":"default","name":"Auto"},{"value":"model-1","configOptions":[{"id":"effort","category":"model_option","type":"select","currentValue":"Extra High","options":[{"value":"low","name":"Low"},{"value":"extra_high","name":":icon-spark:"}]},{"id":"fast","category":"model_config","currentValue":True},{"id":"context","category":"model_config","currentValue":"1m","options":[{"value":"200k","name":"200K"},{"value":"1m","name":"1M"}]}]}]}
 else: continue
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
'`},
		{"cursor fallback", "cursor", `if [ "$1" = acp ]; then exit 1; fi; printf 'Available models:\n* gpt-5-high (default)\ngpt-5-low\n'; printf '%s\n' 'gpt-5-fast' >&2`},
		{"devin acp", "devin", `exec python3 -c '
import json,sys
for line in sys.stdin:
 r=json.loads(line); method=r.get("method"); result={}
 if method=="initialize": result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif method=="session/new": result={"sessionId":"fixture","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"adaptive","options":[{"value":"adaptive","name":"Adaptive"},{"value":"plain","name":"Plain"}]},{"id":"thought_level","name":"Thinking","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]},{"id":"speed","name":"Speed","type":"select","currentValue":"standard","options":[{"value":"standard","name":"Standard"},{"value":"fast","name":"Fast"}]}]}
 elif method=="session/delete": result={}
 else: continue
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
'`},
		{"devin ordered registry", "devin", `if [ "$1" = acp ]; then exit 1; fi; printf '%s' '{"models":{"z":{"id":"z-model"},"a":{"id":"a-model"}}}'`},
		{"devin cli fallback", "devin", `if [ "$1" = acp ]; then exit 1; fi; printf '%s' '{"default":"plain","families":[{"family_label":"Frontier","variants":[{"id":"plain","name":"Plain","reasoningEfforts":["low","high"],"defaultEffort":"high"}]}]}'`},
		{"pi options", "pi", `while IFS= read -r request; do case "$request" in
 *waku-models*) printf '%s\n' '{"id":"waku-models","success":true,"data":{"models":[{"provider":"github-copilot","id":"gpt-5.6-terra","name":"GPT-5.6 Terra","reasoning":true,"thinkingLevelMap":{"off":null,"xhigh":"xhigh","max":"max"}},{"provider":"openai","id":"gpt-mini","reasoning":false}]}}' ;;
 *waku-state*) printf '%s\n' '{"id":"waku-state","success":true,"data":{"model":{"provider":"github-copilot","id":"gpt-5.6-terra"},"thinkingLevel":"xhigh"}}' ;;
 esac; done`},
		{"ohmypi options", "ohMyPi", `while IFS= read -r request; do case "$request" in
 *waku-models*) printf '%s\n' '{"id":"waku-models","success":true,"data":{"models":[{"provider":"deepseek","id":"deepseek-v4-pro","name":"DeepSeek V4 Pro","reasoning":true,"thinking":{"efforts":["low",7,"high","max"]}}]}}' ;;
 *waku-state*) printf '%s\n' '{"id":"waku-state","success":true,"data":{"model":{"provider":"deepseek","id":"deepseek-v4-pro"}}}' ;;
 esac; done`},
		{"codex pages", "codex", `while IFS= read -r request; do
case "$request" in
  *'"method":"initialize"'*) printf '%s\n' '{"id":99,"result":{}}' '{"id":0,"result":{}}' ;;
  *'"method":"model/list"'*) case "$request" in
    *'"id":1'*) printf '%s\n' '{"id":1,"result":{"data":[{"model":"gpt-5.6-luna","displayName":"gpt-5.6-luna","isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Quick"},{"reasoningEffort":"xhigh","description":"Deep"}],"defaultReasoningEffort":"xhigh","serviceTiers":[{"id":"fast","name":"Fast","description":"Priority"}]}],"nextCursor":"page-2"}}' ;;
    *'"id":2'*) printf '%s\n' '{"id":2,"result":{"data":[{"model":"test-model","additionalSpeedTiers":["fast","turbo"]}]}}' ;;
    esac ;;
esac
done`},
		{"claude metadata", "claude", `read -r request; printf '%s\n' '{"type":"control_response","response":{"request_id":"foreign","response":{}}}' '{"type":"control_response","response":{"request_id":"waku-initialize-catalog","response":{"models":[{"value":"default","displayName":"Default","supportsEffort":true,"supportedEffortLevels":["low","high","xhigh"]},{"value":"opus","displayName":"Opus (1M context)","description":"Opus 5.5 with 1M context"},{"value":"haiku","resolvedModel":"claude-haiku-4-5","supportsEffort":false}]}}}'`},
		{"grok cache ordering", "grok", `printf 'Default model: shared\nAvailable models:\n* shared (default)\n'`},
		{"grok cache and stderr", "grok", `printf '\033[32mDefault model: grok-4.6\033[0m\nAvailable models:\n* grok-4.6 (default)\n- custom-model\n'; printf '%s\n' '- grok-4.5' >&2`},
		{"kimi invalid status", "kimi", `case "$*" in *--json*) printf '%s' '{"models":{"x/model-2":{"supportEfforts":["high","low"],"defaultEffort":"bad"}}}' ;; *) printf 'no default\n' ;; esac`},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			dir := t.TempDir()
			binary := filepath.Join(dir, "provider")
			if err := os.WriteFile(binary, []byte("#!/bin/sh\n"+tc.body+"\n"), 0700); err != nil {
				t.Fatal(err)
			}
			if tc.provider == "grok" {
				t.Setenv("GROK_HOME", dir)
				cache := `{"models":{"grok-4.6":{"info":{"id":"grok-4.6","reasoning_efforts":[{"value":"low"},{"value":"turbo","default":true}]}},"custom-model":{"supports_reasoning_effort":false}}}`
				if tc.name == "grok cache ordering" {
					cache = `{"models":{"z":{"id":"shared","reasoning_efforts":[{"value":"low"}]},"a":{"id":"shared","reasoning_efforts":[{"value":"high"}]}}}`
				}
				if err := os.WriteFile(filepath.Join(dir, "models_cache.json"), []byte(cache), 0600); err != nil {
					t.Fatal(err)
				}
			}
			output, request := filepath.Join(dir, "result.json"), filepath.Join(dir, "request.json")
			data, err := json.Marshal(map[string]string{"provider": tc.provider, "binary": binary, "output": output})
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(request, data, 0600); err != nil {
				t.Fatal(err)
			}
			cmd := exec.CommandContext(t.Context(), oracle, "--exact", "model_catalog::tests::go_catalog_discovery_oracle")
			cmd.Env = append(os.Environ(), "GODDARD_GO_CATALOG_ORACLE_REQUEST="+request)
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("Rust oracle failed: %v: %s", err, out)
			}
			rustData, err := os.ReadFile(output)
			if err != nil {
				t.Fatal(err)
			}
			var rust any
			if err := json.Unmarshal(rustData, &rust); err != nil {
				t.Fatal(err)
			}
			var models []providers.Model
			if tc.provider == "copilot" {
				models = discoverCopilotModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "droid" {
				models = discoverDroidModels(context.Background(), binary, nil, nil)
			} else if tc.provider == "cursor" {
				models = discoverCursorModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "devin" {
				models = discoverDevinModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "pi" || tc.provider == "ohMyPi" {
				models = discoverPiModels(context.Background(), binary, tc.provider, nil, nil, translate)
			} else if tc.provider == "codex" {
				models = discoverCodexModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "claude" {
				models = discoverClaudeModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "grok" {
				models = discoverGrokModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "kimi" {
				models = discoverKimiModels(context.Background(), binary, nil, nil, translate)
			} else if tc.provider == "fx" {
				models = discoverFxModels(context.Background(), binary, nil, nil)
			} else {
				models = discoverAntigravityModels(context.Background(), binary, nil, nil)
			}
			models = providers.FoldDiscoveredModels(models, translate)
			goData, err := json.Marshal(models)
			if err != nil {
				t.Fatal(err)
			}
			var goValue any
			if err := json.Unmarshal(goData, &goValue); err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(goValue, rust) {
				t.Fatalf("Go %s\nRust %s", goData, rustData)
			}
		})
	}
}
