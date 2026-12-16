//go:build darwin || linux

package runtimeipc

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestControllerOpensStreamWhileCommandWaits(t *testing.T) {
	root, err := os.MkdirTemp("/tmp", "goddard-control-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(root)
	socket := filepath.Join(root, "host.sock")
	listener, err := net.ListenUnix("unix", &net.UnixAddr{Name: socket, Net: "unix"})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	const instance = "10000000-0000-4000-8000-000000000001"
	const command = "10000000-0000-4000-8000-000000000002"
	endpoint, err := json.Marshal(Endpoint{Namespace: "fixture", Instance: instance, Socket: socket, PID: uint32(os.Getpid())})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "endpoint.json"), endpoint, 0600); err != nil {
		t.Fatal(err)
	}
	entered, release := make(chan struct{}), make(chan struct{})
	defer func() {
		select {
		case <-release:
		default:
			close(release)
		}
	}()
	serverErr := make(chan error, 2)
	go func() {
		for i := 0; i < 2; i++ {
			conn, e := listener.AcceptUnix()
			if e != nil {
				serverErr <- e
				return
			}
			go func(index int) {
				defer conn.Close()
				if _, e := readFrame(conn); e != nil {
					serverErr <- e
					return
				}
				hello := `{"response":"hello","hello":{"protocol":1,"namespace":"fixture","runtimeInstance":"` + instance + `","recovery":{"state":"fresh"}}}`
				if e := writeFrame(conn, json.RawMessage(hello)); e != nil {
					serverErr <- e
					return
				}
				if index == 0 {
					if _, e := readFrame(conn); e != nil {
						serverErr <- e
						return
					}
					close(entered)
					<-release
					receipt := `{"response":"receipt","receipt":{"commandId":"` + command + `","disposition":{"state":"terminal","outcome":{"kind":"completed"}}}}`
					if e := writeFrame(conn, json.RawMessage(receipt)); e != nil {
						serverErr <- e
						return
					}
				}
				serverErr <- nil
			}(i)
		}
	}()
	owner := &SharedController{root: root, credential: "synthetic", namespace: "fixture", instance: instance, hello: CurrentHello(), grant: ControlGrant{Epoch: 1, RetryWindowID: "10000000-0000-4000-8000-000000000003"}}
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	commandDone := make(chan error, 1)
	go func() { _, e := owner.Execute(ctx, command, nil, json.RawMessage(`{"op":"test"}`)); commandDone <- e }()
	select {
	case <-entered:
	case <-ctx.Done():
		t.Fatal("command did not reach host")
	}
	opened := make(chan error, 1)
	go func() {
		stream, e := owner.OpenStream(ctx)
		if e == nil {
			_ = stream.Close()
		}
		opened <- e
	}()
	select {
	case err = <-opened:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		t.Fatal("opening an independent stream waited for the command")
	}
	stopped := make(chan struct{})
	go func() { owner.Stop(); close(stopped) }()
	select {
	case <-stopped:
		t.Fatal("stop passed an in-flight command")
	case <-time.After(30 * time.Millisecond):
	}
	close(release)
	if err = <-commandDone; err != nil {
		t.Fatal(err)
	}
	select {
	case <-stopped:
	case <-ctx.Done():
		t.Fatal("stop did not finish")
	}
	if _, err = owner.OpenStream(ctx); err == nil {
		t.Fatal("stopped controller opened a stream")
	}
	for i := 0; i < 2; i++ {
		if err = <-serverErr; err != nil {
			t.Fatal(err)
		}
	}
}
