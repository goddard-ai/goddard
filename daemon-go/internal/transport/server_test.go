package transport

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestServerHelloReportsBuildCommitAndVersion(t *testing.T) {
	commit := "abc1234"
	server := &Server{
		ProtocolVersion: 21,
		PrimaryToken:    "secret",
		Capabilities:    HelloCapabilities{DaemonVersion: "fixture-version", DaemonCommit: &commit},
		Pair:            func(context.Context, string) PairDecision { return PairDecision{} },
		Handle: func(_ context.Context, conn *websocket.Conn, _ Admission) {
			_, _, _ = conn.ReadMessage()
		},
	}
	httpServer := httptest.NewServer(server)
	defer httpServer.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(httpServer.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(3 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": "00000000-0000-4000-8000-000000000001"}); err != nil {
		t.Fatal(err)
	}
	var hello struct {
		Type          string `json:"type"`
		DaemonVersion string `json:"daemonVersion"`
		DaemonCommit  string `json:"daemonCommit"`
	}
	if err := conn.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	if hello.Type != "hello" || hello.DaemonVersion != "fixture-version" || hello.DaemonCommit != commit {
		t.Fatalf("hello: %+v", hello)
	}
}

func TestServerPairingDeclineDoesNotReturnToken(t *testing.T) {
	decision := make(chan struct{})
	defer close(decision)
	server := &Server{
		ProtocolVersion: 21,
		Pair: func(ctx context.Context, name string) PairDecision {
			if name != "phone" {
				t.Errorf("unexpected device name: %q", name)
			}
			select {
			case <-decision:
			case <-ctx.Done():
			}
			return PairDecision{Granted: false, Token: "must-not-leak", DeclineMessage: "declined"}
		},
		Handle: func(context.Context, *websocket.Conn, Admission) {},
	}
	httpServer := httptest.NewServer(server)
	defer httpServer.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(httpServer.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(3 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "pairRequest", "protocolVersion": 21, "deviceName": "phone"}); err != nil {
		t.Fatal(err)
	}
	var pending map[string]any
	if err := conn.ReadJSON(&pending); err != nil || pending["type"] != "pairPending" {
		t.Fatalf("pending: %+v %v", pending, err)
	}
	decision <- struct{}{}
	var declined map[string]any
	if err := conn.ReadJSON(&declined); err != nil {
		t.Fatal(err)
	}
	if declined["type"] != "pairDeclined" || declined["message"] != "declined" {
		t.Fatalf("declined: %+v", declined)
	}
	if _, ok := declined["token"]; ok {
		t.Fatal("declined pairing returned a token")
	}
}

func TestServerAdmissionAndPairing(t *testing.T) {
	admitted := make(chan Admission, 2)
	decisions := make(chan string, 1)
	server := &Server{
		ProtocolVersion: 21, PrimaryToken: "secret", Credentials: &testCredentials{},
		AllowedOrigins: map[string]struct{}{"https://allowed.example": {}},
		Capabilities:   HelloCapabilities{DaemonVersion: "test", TaskViewsAvailable: true},
		Pair: func(_ context.Context, name string) PairDecision {
			decisions <- name
			return PairDecision{Granted: true, Token: "paired-token", DaemonName: "host"}
		},
		Handle: func(_ context.Context, conn *websocket.Conn, admission Admission) {
			admitted <- admission
			_, _, _ = conn.ReadMessage()
		},
	}
	httpServer := httptest.NewServer(server)
	defer httpServer.Close()
	address := "ws" + strings.TrimPrefix(httpServer.URL, "http") + "/v1"
	dial := func() *websocket.Conn {
		t.Helper()
		conn, _, err := websocket.DefaultDialer.Dial(address, nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = conn.SetReadDeadline(time.Now().Add(3 * time.Second))
		return conn
	}
	send := func(conn *websocket.Conn, message string) map[string]any {
		t.Helper()
		if err := conn.WriteMessage(websocket.TextMessage, []byte(message)); err != nil {
			t.Fatal(err)
		}
		var reply map[string]any
		if err := conn.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		return reply
	}
	const id = "00000000-0000-4000-8000-000000000001"
	t.Run("browser origin denied", func(t *testing.T) {
		header := http.Header{"Origin": []string{"https://attacker.example"}}
		conn, response, err := websocket.DefaultDialer.Dial(address, header)
		if conn != nil {
			conn.Close()
		}
		if err == nil || response == nil || response.StatusCode != http.StatusForbidden {
			t.Fatalf("response=%v err=%v", response, err)
		}
		response.Body.Close()
	})
	t.Run("malformed hello closes without admission", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		if err := conn.WriteMessage(websocket.TextMessage, []byte(`{"type":"hello","protocolVersion":21,"token":null}`)); err != nil {
			t.Fatal(err)
		}
		if _, _, err := conn.ReadMessage(); err == nil {
			t.Fatal("malformed hello was accepted")
		}
		select {
		case value := <-admitted:
			t.Fatalf("unexpected admission: %+v", value)
		default:
		}
	})

	t.Run("primary hello", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		reply := send(conn, `{"type":"hello","protocolVersion":21,"token":"secret","clientId":"`+id+`"}`)
		if reply["type"] != "hello" || reply["protocolVersion"] != float64(21) || reply["taskViewsAvailable"] != true || reply["daemonCommit"] != nil {
			t.Fatalf("hello: %#v", reply)
		}
		select {
		case admission := <-admitted:
			if !admission.Primary || !admission.ReceivesEvents() {
				t.Fatalf("%+v", admission)
			}
		case <-time.After(time.Second):
			t.Fatal("missing admission")
		}
	})
	t.Run("scoped agent", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		reply := send(conn, `{"type":"hello","protocolVersion":21,"token":"agent","clientId":"`+id+`","resumeFrom":[{"sessionId":"`+id+`","runtimeId":"`+id+`","epoch":"`+id+`","sequence":1}]}`)
		if reply["type"] != "hello" {
			t.Fatalf("%#v", reply)
		}
		select {
		case admission := <-admitted:
			if admission.AgentTask != "task-id" || admission.ReceivesEvents() || len(admission.ResumeFrom) != 0 {
				t.Fatalf("%+v", admission)
			}
		case <-time.After(time.Second):
			t.Fatal("missing admission")
		}
	})
	t.Run("reject wrong token", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		reply := send(conn, `{"type":"hello","protocolVersion":21,"token":"bad","clientId":"`+id+`"}`)
		if reply["type"] != "rejected" || reply["message"] != "authentication failed" {
			t.Fatalf("%#v", reply)
		}
	})
	t.Run("pairing pending then granted", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		reply := send(conn, `{"type":"pairRequest","protocolVersion":21,"deviceName":"phone"}`)
		if reply["type"] != "pairPending" {
			t.Fatalf("%#v", reply)
		}
		var granted map[string]any
		if err := conn.ReadJSON(&granted); err != nil {
			t.Fatal(err)
		}
		if granted["type"] != "pairGranted" || granted["token"] != "paired-token" || <-decisions != "phone" {
			t.Fatalf("%#v", granted)
		}
	})
	t.Run("reject wrong pairing version", func(t *testing.T) {
		conn := dial()
		defer conn.Close()
		reply := send(conn, `{"type":"pairRequest","protocolVersion":22,"deviceName":"phone"}`)
		if reply["type"] != "pairDeclined" || reply["message"] != "protocol 22 is unsupported; expected 21" {
			t.Fatalf("%#v", reply)
		}
	})
}

func TestServerRepliesToClosingHandshake(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &connectionBackend{hub: hub}}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{
		ProtocolVersion: 21,
		PrimaryToken:    "secret",
		Capabilities:    HelloCapabilities{DaemonVersion: "test"},
		Pair:            func(context.Context, string) PairDecision { return PairDecision{} },
		Handle:          connection.Handle,
	})
	defer server.Close()
	for _, tc := range []struct {
		name string
		code int
	}{
		{"normal status", websocket.CloseNormalClosure},
		{"empty payload", websocket.CloseNoStatusReceived},
	} {
		t.Run(tc.name, func(t *testing.T) {
			conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
			if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": "00000000-0000-4000-8000-000000000001"}); err != nil {
				t.Fatal(err)
			}
			var hello map[string]any
			if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
				t.Fatalf("hello failed: %v", err)
			}
			if err = conn.WriteControl(websocket.CloseMessage, websocket.FormatCloseMessage(tc.code, ""), time.Now().Add(time.Second)); err != nil {
				t.Fatal(err)
			}
			_, _, err = conn.ReadMessage()
			var closeError *websocket.CloseError
			if !errors.As(err, &closeError) || closeError.Code != tc.code {
				t.Fatalf("expected closing reply with code %d, got %v", tc.code, err)
			}
		})
	}
}
