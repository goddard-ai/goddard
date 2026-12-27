package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

func mockCodexAccount(t *testing.T, handler http.HandlerFunc) *CandidateSettingsBackend {
	t.Helper()
	root := t.TempDir()
	t.Setenv("CODEX_HOME", root)
	t.Setenv("NO_PROXY", "127.0.0.1")
	t.Setenv("no_proxy", "127.0.0.1")
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer synthetic-token" || r.Header.Get("ChatGPT-Account-Id") != "fixture-account" || r.UserAgent() != "waku" {
			t.Error("incorrect usage request headers")
			http.Error(w, "rejected", 403)
			return
		}
		handler(w, r)
	}))
	t.Cleanup(server.Close)
	for name, data := range map[string]string{"auth.json": `{"tokens":{"access_token":"synthetic-token","account_id":"fixture-account"}}`, "config.toml": fmt.Sprintf("chatgpt_base_url = %q\n", server.URL+"/backend-api/")} {
		if err := os.WriteFile(filepath.Join(root, name), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	return &CandidateSettingsBackend{Usage: &usage.Scanner{DataDir: root}}
}

func TestCodexPlanAgainstRust(t *testing.T) {
	var posts atomic.Int32
	b := mockCodexAccount(t, func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/backend-api/wham/usage":
			fmt.Fprint(w, `{"plan_type":"prolite","rate_limit":{"primary_window":{"used_percent":104.1,"limit_window_seconds":18000,"reset_at":42},"secondary_window":{"used_percent":-1,"limit_window_seconds":604800}},"additional_rate_limits":[{"limit_name":"Spark","rate_limit":{"primary_window":{"used_percent":1}}},{"limit_name":"GPT","rate_limit":{"secondary_window":{"used_percent":56.5,"limit_window_seconds":86400}}}],"rate_limit_reset_credits":{"available_count":3}}`)
		case "/backend-api/wham/rate-limit-reset-credits":
			fmt.Fprint(w, `{"credits":[{"status":"redeemed","expires_at":"2025-01-01T00:00:00Z"},{"status":"available","expires_at":"2028-01-01T00:00:00Z"},{"status":"available","expires_at":"2027-01-01T00:00:00Z"}]}`)
		case "/backend-api/wham/rate-limit-reset-credits/consume":
			var body map[string]string
			if r.Method != "POST" || json.NewDecoder(r.Body).Decode(&body) != nil || body["redeem_request_id"] != "fixture-id" {
				t.Error("changed redemption request")
			}
			posts.Add(1)
			fmt.Fprint(w, `{"code":"already_redeemed"}`)
		default:
			t.Error("unknown plan request")
			w.WriteHeader(404)
		}
	})
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	for i, cmd := range []map[string]any{{"type": "fetchPlanUsage", "provider": "codex"}, {"type": "consumeCodexResetCredit", "redeemRequestId": "fixture-id"}} {
		got, want := request(goClient, 6200+i, cmd), request(rustClient, 6200+i, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Go %v Rust %v", got, want)
		}
	}
	if posts.Load() != 2 {
		t.Fatal("unexpected redemption count")
	}
}

func TestCodexPlanRedemptionLockAndFailedRefresh(t *testing.T) {
	started := make(chan struct{}, 1)
	release := make(chan struct{})
	var calls atomic.Int32
	b := mockCodexAccount(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method == "POST" {
			calls.Add(1)
			started <- struct{}{}
			select {
			case <-release:
			case <-r.Context().Done():
				return
			}
			fmt.Fprint(w, `{"code":"reset"}`)
			return
		}
		w.WriteHeader(429)
	})
	req := transport.Request{Command: json.RawMessage(`{"type":"consumeCodexResetCredit","redeemRequestId":"retry-1"}`)}
	if _, err := b.Handle(t.Context(), req, "agent"); err == nil {
		t.Fatal("agent could spend credits")
	}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan string, 1)
	go func() {
		raw, err := b.Handle(ctx, req, "")
		if err != nil {
			done <- err.Error()
			return
		}
		done <- string(raw)
	}()
	select {
	case <-started:
	case response := <-done:
		t.Fatal(response)
	}
	_, err := b.Handle(ctx, req, "")
	close(release)
	if err == nil || !strings.Contains(err.Error(), "already in flight") {
		t.Fatal("accepted concurrent redemption", err)
	}
	if result := <-done; !strings.Contains(result, `"outcome":"reset"`) || !strings.Contains(result, `"usage":null`) || calls.Load() != 1 {
		t.Fatal(result)
	}
	raw, err := b.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"fetchPlanUsage","provider":"codex"}`)}, "")
	if err != nil || !strings.Contains(string(raw), `"key":"usage_error.rate_limited"`) {
		t.Fatal(string(raw), err)
	}
}

func TestGrokPlanAgainstRust(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("shell fixture")
	}
	binary := filepath.Join(t.TempDir(), "grok")
	if err := os.WriteFile(binary, []byte(`#!/bin/sh
set -eu
test "$1 $2" = "agent stdio"
test "$GROK_OAUTH2_REFERRER" = waku
IFS= read -r first
case "$first" in *initialize*) ;; *) exit 1 ;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{}}'
IFS= read -r next
case "$next" in *_x.ai/billing*) ;; *) exit 1 ;; esac
echo '{"jsonrpc":"2.0","id":2,"result":{"subscription_tier":" Team ","config":{"monthlyLimit":{"val":40},"usage":{"totalUsed":{"val":23}},"currentPeriod":{"type":"WEEKLY","end":"2027-01-01T00:00:00Z"}}}}'
`), 0700); err != nil {
		t.Fatal(err)
	}
	b := &CandidateSettingsBackend{Usage: &usage.Scanner{}, PlanProviders: &FixtureProviderProbeBackend{}}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	cmd := map[string]any{"type": "fetchPlanUsage", "provider": "grok", "binaryOverride": binary}
	got, want := request(goClient, 6220, cmd), request(rustClient, 6220, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Go %v Rust %v", got, want)
	}
}

func TestCopilotPlanAccount(t *testing.T) {
	host, token := copilotAccount(t.Context(), []string{"GH_HOST=api.enterprise.test", "GH_TOKEN=second", "COPILOT_API_TOKEN=first"})
	if token != "first" || host != "api.enterprise.test" {
		t.Fatal("credential or enterprise host precedence")
	}
	if _, token := copilotAccount(t.Context(), []string{"GH_HOST=enterprise.test@other.test", "GH_TOKEN=fixture"}); token != "" {
		t.Fatal("accepted invalid host")
	}
	if runtime.GOOS == "windows" {
		t.Skip("shell fixture")
	}
	root := t.TempDir()
	if err := os.WriteFile(filepath.Join(root, "gh"), []byte("#!/bin/sh\ntest \"$*\" = 'auth token --hostname enterprise.test' && echo fixture\n"), 0700); err != nil {
		t.Fatal(err)
	}
	host, token = copilotAccount(t.Context(), []string{"GH_HOST=enterprise.test", "PATH=" + root})
	if host != "api.enterprise.test" || token != "fixture" {
		t.Fatal("failed to read synthetic CLI account")
	}
}

func TestAmpPlanAgainstRust(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("shell fixture")
	}
	t.Setenv("AMP_API_KEY", "")
	t.Setenv("SHELL", "/bin/sh")
	binary := filepath.Join(t.TempDir(), "amp")
	if err := os.WriteFile(binary, []byte(`#!/bin/sh
set -eu
test "$1" = usage
test "$NO_COLOR" = 1
echo 'Amp Free: 74% remaining today' >&2
echo 'Amp Pro Tier: agent usage $42.50 of $100.00 remaining' >&2
`), 0700); err != nil {
		t.Fatal(err)
	}
	b := &CandidateSettingsBackend{Usage: &usage.Scanner{}, PlanProviders: &FixtureProviderProbeBackend{}}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	cmd := map[string]any{"type": "fetchPlanUsage", "provider": "amp", "binaryOverride": binary}
	got, want := request(goClient, 6221, cmd), request(rustClient, 6221, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Go %v Rust %v", got, want)
	}
}
