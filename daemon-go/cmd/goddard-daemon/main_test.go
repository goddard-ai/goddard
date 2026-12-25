//go:build unix

package main

import (
	"context"
	"encoding/json"
	"io"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidatePublishesReadinessAndAcceptsHello(t *testing.T) {
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
	t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-test")
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	reader, writer := io.Pipe()
	defer reader.Close()
	done := make(chan error, 1)
	go func() {
		err := run(ctx, nil, writer, io.Discard)
		_ = writer.CloseWithError(err)
		done <- err
	}()
	var ready transport.DaemonReady
	if err := json.NewDecoder(reader).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	deadline, _ := ctx.Deadline()
	_ = ws.SetReadDeadline(deadline)
	if err := ws.WriteJSON(map[string]any{"type": "hello", "token": "isolated-test", "clientId": "20000000-0000-4000-8000-000000000012", "protocolVersion": ready.ProtocolVersion}); err != nil {
		t.Fatal(err)
	}
	var hello struct{ Type string }
	if err := ws.ReadJSON(&hello); err != nil || hello.Type != "hello" {
		t.Fatalf("hello = %q, err = %v", hello.Type, err)
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
