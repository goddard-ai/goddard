package main

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestIntegrationProxyHelperProcess(t *testing.T) {
	if os.Getenv("GODDARD_FIXTURE_TEST_CHILD") != "1" {
		return
	}
	separator := 0
	for i, arg := range os.Args {
		if arg == "--" {
			separator = i + 1
			break
		}
	}
	if separator == 0 {
		os.Exit(2)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[separator:], os.Stdout, os.Stderr); err != nil {
		os.Exit(1)
	}
}

func TestFixtureIntegrationProxyLifecycle(t *testing.T) {
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer synthetic-upstream" {
			t.Error("incorrect upstream credentials")
		}
		_, _ = io.WriteString(w, "synthetic response")
	}))
	defer upstream.Close()
	root, migrations := prepareFixture(t)
	doc, err := json.Marshal(map[string]any{"mcp_servers": []any{map[string]any{"id": "synthetic", "transport": "http", "url": upstream.URL, "headers": map[string]string{"Authorization": "Bearer synthetic-upstream"}}}})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "settings.json"), doc, 0600); err != nil {
		t.Fatal(err)
	}
	var previousToken string
	for i := 0; i < 2; i++ {
		args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", root, "--partial-settings", "--integration-proxy"}
		var cmd *exec.Cmd
		if binary := os.Getenv("GODDARD_GO_FIXTURE_BINARY"); binary != "" {
			cmd = exec.Command(binary, args...)
		} else {
			cmd = exec.Command(os.Args[0], append([]string{"-test.run=^TestIntegrationProxyHelperProcess$", "--"}, args...)...)
		}
		cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = cmd.Start(); err != nil {
			t.Fatal(err)
		}
		done := make(chan error, 1)
		go func() { done <- cmd.Wait() }()
		t.Cleanup(func() {
			_ = cmd.Process.Kill()
		})
		var ready struct {
			Address string `json:"address"`
			Proxy   string `json:"integrationProxyAddress"`
		}
		if err = json.NewDecoder(bufio.NewReader(stdout)).Decode(&ready); err != nil {
			t.Fatal("fixture readiness failed")
		}
		host, _, err := net.SplitHostPort(ready.Proxy)
		if err != nil || host != "127.0.0.1" || ready.Address == "" {
			t.Fatal("proxy was not loopback ready")
		}
		data, err := os.ReadFile(filepath.Join(root, "settings.json"))
		if err != nil {
			t.Fatal(err)
		}
		var settings struct {
			Token string `json:"integrations_proxy_token"`
		}
		if json.Unmarshal(data, &settings) != nil || !strings.HasPrefix(settings.Token, "gmi") || len(settings.Token) != 67 {
			t.Fatal("proxy token missing")
		}
		if previousToken != "" && settings.Token != previousToken {
			t.Fatal("proxy token changed across restart")
		}
		previousToken = settings.Token
		client := &http.Client{Timeout: 5 * time.Second}
		for _, item := range []struct {
			token  string
			status int
		}{{"invalid", 401}, {settings.Token, 200}} {
			req, err := http.NewRequest("POST", fmt.Sprintf("http://%s/mcp/synthetic", ready.Proxy), strings.NewReader("body"))
			if err != nil {
				t.Fatal(err)
			}
			req.Header.Set("Authorization", "Bearer "+item.token)
			response, err := client.Do(req)
			if err != nil {
				t.Fatal(err)
			}
			body, err := io.ReadAll(response.Body)
			_ = response.Body.Close()
			if err != nil || response.StatusCode != item.status || (item.status == 200 && string(body) != "synthetic response") {
				t.Fatal("proxy request failed")
			}
		}
		if err = cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatal(err)
		}
		select {
		case err = <-done:
			if err != nil {
				t.Fatal("fixture did not stop cleanly")
			}
		case <-time.After(10 * time.Second):
			t.Fatal("fixture shutdown timed out")
		}
		conn, err := net.DialTimeout("tcp", ready.Proxy, time.Second)
		if err == nil {
			_ = conn.Close()
			t.Fatal("proxy survived fixture shutdown")
		}
	}
}
