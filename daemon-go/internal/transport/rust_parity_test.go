package transport

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"strconv"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// The optional oracle verifies the Go admission policy against the actual
// Rust daemon. It never opens the user's data or uses a real credential.
func TestRustHandshakeParity(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon executable")
	}
	root := t.TempDir()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", strconv.Itoa(os.Getpid()), "--allow-origin", "https://app.example")
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=parity-test-token", "PATH=" + os.Getenv("PATH")}
	if systemRoot := os.Getenv("SystemRoot"); systemRoot != "" {
		cmd.Env = append(cmd.Env, "SystemRoot="+systemRoot)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	type readyMessage struct {
		Address string `json:"address"`
	}
	readyResult := make(chan struct {
		ready readyMessage
		err   error
	}, 1)
	go func() {
		var ready readyMessage
		err := json.NewDecoder(stdout).Decode(&ready)
		readyResult <- struct {
			ready readyMessage
			err   error
		}{ready, err}
	}()
	var address string
	select {
	case result := <-readyResult:
		if result.err != nil {
			t.Fatalf("readiness: %v", result.err)
		}
		address = result.ready.Address
	case <-time.After(15 * time.Second):
		t.Fatal("daemon readiness timed out")
	}
	allowed := map[string]struct{}{"https://app.example": {}}
	candidate := httptest.NewServer(&Server{
		ProtocolVersion: 21, PrimaryToken: "parity-test-token", AllowedOrigins: allowed,
		Pair:   func(context.Context, string) PairDecision { return PairDecision{} },
		Handle: func(context.Context, *websocket.Conn, Admission) {},
	})
	defer candidate.Close()
	for _, side := range []struct{ name, host string }{{"rust", address}, {"go", candidate.Listener.Addr().String()}} {
		t.Run(side.name, func(t *testing.T) {
			for _, tc := range []struct {
				name, origin, marker, token, reply string
			}{
				{"native", "", "", "parity-test-token", "hello"},
				{"case mismatch", "", "", "Parity-test-token", "rejected"},
				{"longer token", "", "", "parity-test-token-extra", "rejected"},
				{"allowed browser", "https://app.example", "", "parity-test-token", "hello"},
				{"unknown browser", "https://app.waku.test", "", "", ""},
				{"native marker", "http://192.168.0.114:34125", "native", "parity-test-token", "hello"},
				{"invalid marker", "https://attacker.example", "browser", "", ""},
			} {
				t.Run(tc.name, func(t *testing.T) {
					header := http.Header{}
					if tc.origin != "" {
						header.Set("Origin", tc.origin)
					}
					if tc.marker != "" {
						header.Set(nativeClientHeader, tc.marker)
					}
					conn, response, err := websocket.DefaultDialer.Dial("ws://"+side.host+"/v1", header)
					if conn != nil {
						defer conn.Close()
					}
					if tc.reply == "" {
						if err != websocket.ErrBadHandshake || response == nil || response.StatusCode != http.StatusForbidden {
							t.Fatalf("expected HTTP 403, got %v (%v)", response, err)
						}
						return
					}
					if err != nil {
						t.Fatal(err)
					}
					_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
					if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": tc.token, "clientId": "00000000-0000-4000-8000-000000000001", "historicalTranscriptInvalidation": true}); err != nil {
						t.Fatal(err)
					}
					var reply struct{ Type string }
					if err := conn.ReadJSON(&reply); err != nil || reply.Type != tc.reply {
						t.Fatalf("expected %s, got %s (%v)", tc.reply, reply.Type, err)
					}
				})
			}
		})
	}
	for _, tt := range []struct {
		path, origin, native string
		present              bool
	}{
		{"/v1", "", "", false}, {"/v1?x=1", "", "", false},
		{"/v1", "https://app.example", "", true}, {"/v1", "https://app.example/", "", true},
		{"/v1", "", "", true}, {"/v1", "https://other.example", "native", true},
		{"/v1", "https://other.example", "browser", true}, {"/wrong", "https://other.example", "", true},
		{"/%76%31", "", "", false},
	} {
		t.Run(fmt.Sprintf("%s_%s_%s_%v", tt.path, tt.origin, tt.native, tt.present), func(t *testing.T) {
			conn, err := net.DialTimeout("tcp", address, 5*time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
			request, err := http.NewRequest(http.MethodGet, "http://"+address+tt.path, nil)
			if err != nil {
				t.Fatal(err)
			}
			if tt.present {
				request.Header.Set("Origin", tt.origin)
			}
			if tt.native != "" {
				request.Header.Set(nativeClientHeader, tt.native)
			}
			request.Header.Set("Upgrade", "websocket")
			request.Header.Set("Connection", "Upgrade")
			request.Header.Set("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
			request.Header.Set("Sec-WebSocket-Version", "13")
			if err := request.Write(conn); err != nil {
				t.Fatal(err)
			}
			response, err := http.ReadResponse(bufio.NewReader(conn), request)
			if err != nil {
				t.Fatal(err)
			}
			defer response.Body.Close()
			want := http.StatusSwitchingProtocols
			if rejected := ValidateHandshake(request, allowed); rejected != nil {
				want = rejected.Status
			}
			if response.StatusCode != want {
				t.Errorf("Rust status %d, Go policy %d", response.StatusCode, want)
			}
		})
	}
}
