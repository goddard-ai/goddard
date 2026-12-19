//go:build unix

package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestFixtureOriginOrder(t *testing.T) {
	var origins fixtureOrigins
	want := []string{"https://app.waku.test", "http://localhost:3000"}
	for _, origin := range want {
		if err := origins.Set(origin); err != nil {
			t.Fatal(err)
		}
	}
	if !slices.Equal(origins, want) {
		t.Fatalf("origins %q, want %q", origins, want)
	}
}

func TestFixtureDesktopStartupMatchesRust(t *testing.T) {
	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			rust := os.Getenv("GODDARD_COMPAT_DAEMON")
			if kind == "rust" && rust == "" {
				t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
			}
			root, migrations := prepareFixture(t)
			parent := exec.Command("/bin/sleep", "30")
			if err := parent.Start(); err != nil {
				t.Fatal(err)
			}
			defer func() { _ = parent.Process.Kill(); _ = parent.Wait() }()
			args := []string{"--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(parent.Process.Pid)}
			origins := []string{"https://app.waku.test", "http://localhost:3000", "https://allowed.example"}
			for _, origin := range origins {
				args = append(args, "--allow-origin", origin)
			}
			var cmd *exec.Cmd
			if kind == "go" {
				args = append([]string{"-test.run=^TestFixtureHelperProcess$", "--", "--fixture-dir", root, "--migration-dir", migrations}, args...)
				cmd = exec.Command(os.Args[0], args...)
			} else {
				cmd = exec.Command(rust, args...)
			}
			cmd.Env = []string{"HOME=" + root, "PATH=" + os.Getenv("PATH"), "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "GODDARD_FIXTURE_TEST_CHILD=1"}
			stdout, err := cmd.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err = cmd.Start(); err != nil {
				t.Fatal(err)
			}
			defer func() { _ = cmd.Process.Kill() }()
			ready := make(chan string, 1)
			go func() {
				var value struct {
					Address  string `json:"address"`
					Protocol uint32 `json:"protocolVersion"`
					PID      int    `json:"pid"`
				}
				if json.NewDecoder(bufio.NewReader(stdout)).Decode(&value) != nil || value.Protocol != 21 || value.PID != cmd.Process.Pid {
					ready <- ""
					return
				}
				ready <- value.Address
			}()
			var address string
			select {
			case address = <-ready:
			case <-time.After(15 * time.Second):
				t.Fatal("readiness timed out")
			}
			if !strings.HasPrefix(address, "127.0.0.1:") {
				t.Fatalf("invalid readiness address: %q", address)
			}
			for _, origin := range origins {
				allowed := http.Header{"Origin": []string{origin}}
				conn, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", allowed)
				if err != nil {
					t.Fatalf("allowed origin %s: %v", origin, err)
				}
				_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
				if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
					t.Fatal(err)
				}
				var hello map[string]any
				if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
					t.Fatalf("authenticated hello: %v", err)
				}
				_ = conn.Close()
			}
			denied := http.Header{"Origin": []string{"https://denied.example"}}
			conn, response, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", denied)
			if conn != nil {
				_ = conn.Close()
			}
			if err == nil || response == nil || response.StatusCode != http.StatusForbidden {
				t.Fatalf("unexpected disallowed origin result: %v", err)
			}
			_ = response.Body.Close()
			if err = parent.Process.Kill(); err != nil {
				t.Fatal(err)
			}
			_ = parent.Wait()
			done := make(chan error, 1)
			go func() { done <- cmd.Wait() }()
			select {
			case err = <-done:
				if err != nil {
					t.Fatalf("daemon did not exit cleanly after parent death: %v", err)
				}
			case <-time.After(8 * time.Second):
				_ = cmd.Process.Kill()
				<-done
				t.Fatal("daemon survived parent death")
			}
		})
	}
}

func TestFixtureRejectsNonLoopbackBind(t *testing.T) {
	root, migrations := prepareFixture(t)
	cmd := exec.Command(os.Args[0], "-test.run=^TestFixtureHelperProcess$", "--", "--fixture-dir", root, "--migration-dir", migrations, "--bind", "0.0.0.0:0")
	cmd.Env = []string{"HOME=" + root, "PATH=" + os.Getenv("PATH"), "GODDARD_DAEMON_TOKEN=fixture-secret", "GODDARD_FIXTURE_TEST_CHILD=1"}
	out, err := cmd.Output()
	if err == nil || len(out) != 0 {
		t.Fatalf("non-loopback fixture reported readiness: %q %v", out, err)
	}
}
