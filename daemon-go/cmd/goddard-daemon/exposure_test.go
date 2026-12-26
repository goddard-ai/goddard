package main

import (
	"fmt"
	"io"
	"net"
	"net/http"
	"strconv"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
)

func TestExposureReusesPortAndRetiresOldConnections(t *testing.T) {
	s := exposureService{
		ctx: t.Context(),
		listen: func(network, address string) (net.Listener, error) {
			_, port, err := net.SplitHostPort(address)
			if err != nil {
				return nil, err
			}
			return net.Listen(network, net.JoinHostPort("127.0.0.1", port))
		},
		handler: func(config *backend.ExposureConfig) http.Handler {
			return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Header.Get("Authorization") != "Bearer "+config.Token {
					w.WriteHeader(http.StatusUnauthorized)
					return
				}
				w.WriteHeader(http.StatusNoContent)
			})
		},
	}
	defer s.set(nil)
	port, err := s.set(&backend.ExposureConfig{Token: "first"})
	if err != nil {
		t.Fatal(err)
	}
	address := net.JoinHostPort("127.0.0.1", strconv.Itoa(int(*port)))
	conn, err := net.Dial("tcp", address)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(3 * time.Second))
	if _, err := fmt.Fprintf(conn, "GET / HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer first\r\n\r\n"); err != nil {
		t.Fatal(err)
	}
	var response [128]byte
	if _, err := conn.Read(response[:]); err != nil {
		t.Fatal(err)
	}
	rotated, err := s.set(&backend.ExposureConfig{Port: *port, Token: "second"})
	if err != nil || rotated == nil || *rotated != *port {
		t.Fatalf("credential rotation did not reuse the same port: %v", err)
	}
	if _, err := io.Copy(io.Discard, conn); err != nil {
		t.Fatalf("old connection did not close: %v", err)
	}
	client := &http.Client{Timeout: 3 * time.Second}
	for _, check := range []struct {
		token string
		want  int
	}{{"first", 401}, {"second", 204}} {
		req, err := http.NewRequest(http.MethodGet, "http://"+address, nil)
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Authorization", "Bearer "+check.token)
		response, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		response.Body.Close()
		if response.StatusCode != check.want {
			t.Fatalf("response = %d, want %d", response.StatusCode, check.want)
		}
	}
	if _, err := s.set(nil); err != nil {
		t.Fatal(err)
	}
	if conn, err := net.DialTimeout("tcp", address, time.Second); err == nil {
		conn.Close()
		t.Fatal("listener still accepted connections after unexposing")
	}
}
