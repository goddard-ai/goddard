package main

import (
	"bufio"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/gorilla/websocket"
)

func TestOAuthFixtureHelperProcess(t *testing.T) {
	if os.Getenv("GODDARD_OAUTH_TEST_CHILD") != "1" {
		return
	}
	target := os.Getenv("GODDARD_OAUTH_TEST_TARGET")
	index := 0
	for i, arg := range os.Args {
		if arg == "--" {
			index = i + 1
			break
		}
	}
	if index == 0 || target == "" {
		os.Exit(2)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	deps := fixtureDependencies{
		OAuthTarget: func(snapshot []byte, id string) (string, *string, error) {
			selected, scope, err := integrations.CatalogAuthorizationTarget(snapshot, id)
			if err != nil || selected != "https://mcp.linear.app/mcp/readonly" {
				return "", nil, errors.New("unexpected test integration")
			}
			return target + "/v2/mcp", scope, nil
		},
		OAuthOpen: func(raw string) error {
			parsed, err := url.Parse(raw)
			if err != nil || parsed.Scheme != "http" || parsed.Host != strings.TrimPrefix(target, "http://") {
				return errors.New("unexpected test authorization endpoint")
			}
			client := http.Client{Timeout: 5 * time.Second}
			response, err := client.Get(raw)
			if err != nil {
				return err
			}
			defer response.Body.Close()
			_, _ = io.Copy(io.Discard, response.Body)
			return nil
		},
	}
	if err := runWithDependencies(ctx, os.Args[index:], os.Stdout, os.Stderr, deps); err != nil {
		os.Exit(1)
	}
}

func TestOAuthFixtureProcessWithLocalAuthorization(t *testing.T) {
	entered := make(chan struct{}, 1)
	release := make(chan struct{})
	var releaseOnce sync.Once
	var challenge, redirect string
	var mu sync.Mutex
	var tokenRequests atomic.Int32
	var upstream *httptest.Server
	upstream = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/.well-known/oauth-protected-resource/v2/mcp":
			_, _ = fmt.Fprintf(w, `{"resource":%q,"authorization_servers":[%q]}`, upstream.URL+"/resource", upstream.URL+"/issuer")
		case "/.well-known/oauth-authorization-server/issuer":
			_, _ = fmt.Fprintf(w, `{"authorization_endpoint":%q,"token_endpoint":%q,"registration_endpoint":%q}`, upstream.URL+"/authorize", upstream.URL+"/token", upstream.URL+"/register")
		case "/register":
			_, _ = fmt.Fprint(w, `{"client_id":"synthetic-client","client_secret":"synthetic-client-secret"}`)
		case "/authorize":
			q := r.URL.Query()
			if q.Get("scope") != "read" || q.Get("code_challenge_method") != "S256" {
				t.Error("authorization parameters differ")
			}
			mu.Lock()
			challenge = q.Get("code_challenge")
			redirect = q.Get("redirect_uri")
			mu.Unlock()
			callback, err := url.Parse(q.Get("redirect_uri"))
			if err != nil {
				t.Error("invalid callback")
				return
			}
			v := callback.Query()
			v.Set("state", q.Get("state"))
			v.Set("code", "synthetic-code")
			callback.RawQuery = v.Encode()
			http.Redirect(w, r, callback.String(), http.StatusFound)
		case "/token":
			tokenRequests.Add(1)
			if r.ParseForm() != nil {
				t.Error("invalid token form")
			}
			digest := sha256.Sum256([]byte(r.Form.Get("code_verifier")))
			mu.Lock()
			expectedChallenge, expectedRedirect := challenge, redirect
			mu.Unlock()
			if base64.RawURLEncoding.EncodeToString(digest[:]) != expectedChallenge || r.Form.Get("redirect_uri") != expectedRedirect || r.Form.Get("resource") != upstream.URL+"/resource" || r.Form.Get("code") != "synthetic-code" {
				t.Error("token exchange differs")
			}
			select {
			case entered <- struct{}{}:
			default:
			}
			select {
			case <-release:
			case <-r.Context().Done():
				return
			}
			_, _ = fmt.Fprint(w, `{"access_token":"synthetic-access","refresh_token":"synthetic-refresh","expires_in":3600}`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer upstream.Close()
	defer releaseOnce.Do(func() { close(release) })
	root, migrations := prepareFixture(t)
	args := []string{"-test.run=^TestOAuthFixtureHelperProcess$", "--", "--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", root, "--partial-settings", "--integration-proxy", "--integration-json-provider-files", "--integration-oauth"}
	cmd := exec.Command(os.Args[0], args...)
	cmd.Env = append(os.Environ(), "GODDARD_OAUTH_TEST_CHILD=1", "GODDARD_OAUTH_TEST_TARGET="+upstream.URL, "GODDARD_DAEMON_TOKEN=fixture-secret")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	var ready struct {
		Address string `json:"address"`
		Home    string `json:"integrationProviderHome"`
	}
	if json.NewDecoder(bufio.NewReader(stdout)).Decode(&ready) != nil || ready.Address == "" || ready.Home == "" {
		t.Fatal("fixture readiness failed")
	}
	connect := func(id string) *websocket.Conn {
		t.Helper()
		ws, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = ws.Close() })
		_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
		if ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": id}) != nil {
			t.Fatal("hello request failed")
		}
		var hello map[string]any
		if ws.ReadJSON(&hello) != nil || hello["type"] != "hello" {
			t.Fatal("hello failed")
		}
		return ws
	}
	source := connect("40000000-0000-4000-8000-000000000021")
	peer := connect("40000000-0000-4000-8000-000000000022")
	send := func(ws *websocket.Conn, n int, command map[string]any) {
		t.Helper()
		id := fmt.Sprintf("50000000-0000-4000-8000-%012d", n)
		if ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}) != nil {
			t.Fatal("request failed")
		}
		var response map[string]any
		if ws.ReadJSON(&response) != nil || response["type"] != "response" || response["requestId"] != id {
			t.Fatal("unexpected response")
		}
		out, ok := response["outcome"].(map[string]any)
		if !ok || out["status"] != "ok" {
			t.Fatal("command failed")
		}
	}
	send(peer, 99, map[string]any{"type": "getSettings"})
	send(source, 1, map[string]any{"type": "connectIntegration", "id": "linear", "variantId": "read-only", "providers": []any{"claude"}})
	var pending map[string]any
	if peer.ReadJSON(&pending) != nil || pending["type"] != "settingsChanged" {
		t.Fatal("pending notification missing")
	}
	data, _ := json.Marshal(pending)
	if !strings.Contains(string(data), `"auth":"needsAuth"`) {
		t.Fatal("pending authorization state missing")
	}
	select {
	case <-entered:
	case <-time.After(5 * time.Second):
		t.Fatal("local token exchange did not begin")
	}
	send(source, 2, map[string]any{"type": "startIntegrationAuth", "id": "linear"})
	releaseOnce.Do(func() { close(release) })
	for _, ws := range []*websocket.Conn{source, peer} {
		var event map[string]any
		if ws.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
			t.Fatal("completion notification missing")
		}
		encoded, _ := json.Marshal(event)
		if !strings.Contains(string(encoded), `"auth":"connected"`) || strings.Contains(string(encoded), "synthetic-access") {
			t.Fatal("invalid completion notification")
		}
	}
	if tokenRequests.Load() != 1 {
		t.Fatal("duplicate OAuth attempt was not coalesced")
	}
	credential, err := os.ReadFile(filepath.Join(root, "secrets", "linear.secret"))
	if err != nil {
		t.Fatal("credential missing")
	}
	var stored struct {
		Kind    string `json:"kind"`
		Access  string `json:"access_token"`
		Refresh string `json:"refresh_token"`
	}
	if json.Unmarshal(credential, &stored) != nil || stored.Kind != "oAuth" || stored.Access != "synthetic-access" || stored.Refresh != "synthetic-refresh" {
		t.Fatal("stored OAuth credential differs")
	}
	config, err := os.ReadFile(filepath.Join(ready.Home, ".claude.json"))
	if err != nil || !strings.Contains(string(config), "goddard_linear") || strings.Contains(string(config), "synthetic-access") {
		t.Fatal("provider configuration invalid")
	}
}
