//go:build unix

package main

import (
	"context"
	"encoding/json"
	"io"
	"sync"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidateWebSocketPairingAcrossRestart(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
	t.Setenv("WAKU_RUNTIME_HOST_BIN", "")
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", "")
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	start := func() (transport.DaemonReady, func()) {
		t.Helper()
		t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-primary")
		child, stop := context.WithCancel(ctx)
		reader, writer := io.Pipe()
		done := make(chan error, 1)
		go func() {
			err := run(child, nil, writer, io.Discard)
			_ = writer.CloseWithError(err)
			done <- err
		}()
		shutdown := sync.OnceFunc(func() {
			stop()
			_ = reader.Close()
			if err := <-done; err != nil {
				t.Errorf("candidate shutdown: %v", err)
			}
		})
		t.Cleanup(shutdown)
		var ready transport.DaemonReady
		if err := json.NewDecoder(reader).Decode(&ready); err != nil {
			t.Fatal(err)
		}
		return ready, shutdown
	}
	dial := func(ready transport.DaemonReady) *websocket.Conn {
		t.Helper()
		ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		deadline, _ := ctx.Deadline()
		_ = ws.SetReadDeadline(deadline)
		t.Cleanup(func() { _ = ws.Close() })
		return ws
	}
	write := func(ws *websocket.Conn, body any) {
		t.Helper()
		if err := ws.WriteJSON(body); err != nil {
			t.Fatal(err)
		}
	}
	type message struct {
		Type, Token, RequestID string
		State                  struct {
			Pending []struct{ RequestID string }
			Clients []struct{ ClientID string }
		}
		Outcome struct{ Status string }
	}
	read := func(ws *websocket.Conn, kind string) message {
		t.Helper()
		for {
			var result message
			if err := ws.ReadJSON(&result); err != nil {
				t.Fatalf("waiting for %s: %v", kind, err)
			}
			if result.Type == kind {
				return result
			}
		}
	}
	hello := func(ws *websocket.Conn, ready transport.DaemonReady, token, expected string) {
		t.Helper()
		write(ws, map[string]any{"type": "hello", "protocolVersion": ready.ProtocolVersion, "token": token,
			"clientId": "20000000-0000-4000-8000-000000000071"})
		var response struct{ Type string }
		if err := ws.ReadJSON(&response); err != nil || response.Type != expected {
			t.Fatalf("hello response = %q, want %q, error = %v", response.Type, expected, err)
		}
	}
	send := func(ws *websocket.Conn, id string, command map[string]any) {
		t.Helper()
		write(ws, map[string]any{"type": "request", "requestId": id,
			"sessionId": "00000000-0000-0000-0000-000000000000", "runtimeId": "00000000-0000-0000-0000-000000000000", "command": command})
	}

	ready, shutdown := start()
	primary := dial(ready)
	hello(primary, ready, "isolated-primary", "hello")
	requester := dial(ready)
	write(requester, map[string]any{"type": "pairRequest", "deviceName": "Fixture phone", "protocolVersion": ready.ProtocolVersion})
	read(requester, "pairPending")
	pending := read(primary, "pairingChanged")
	if len(pending.State.Pending) != 1 {
		t.Fatal("desktop did not receive the pending request")
	}
	send(primary, "20000000-0000-4000-8000-000000000072", map[string]any{
		"type": "respondPairRequest", "requestId": pending.State.Pending[0].RequestID, "accept": true,
	})
	granted := read(requester, "pairGranted")
	if granted.Token == "" {
		t.Fatal("pairing approval returned no token")
	}
	var clientID string
	for clientID == "" {
		var result message
		if err := primary.ReadJSON(&result); err != nil {
			t.Fatal(err)
		}
		if result.Type == "pairingChanged" && len(result.State.Clients) == 1 {
			clientID = result.State.Clients[0].ClientID
		}
	}
	_ = primary.Close()
	_ = requester.Close()
	shutdown()
	ready, shutdown = start()
	defer shutdown()
	primary = dial(ready)
	hello(primary, ready, "isolated-primary", "hello")
	paired := dial(ready)
	hello(paired, ready, granted.Token, "hello")
	send(primary, "20000000-0000-4000-8000-000000000073", map[string]any{"type": "revokePairedClient", "clientId": clientID})
	if reply := read(primary, "response"); reply.Outcome.Status != "ok" {
		t.Fatal("desktop could not revoke the paired client")
	}
	hello(dial(ready), ready, granted.Token, "rejected")
}
