package transport

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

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
