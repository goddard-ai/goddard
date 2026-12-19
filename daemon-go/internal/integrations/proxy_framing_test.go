package integrations

import (
	"bufio"
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func proxyConnection(t *testing.T, upstream http.HandlerFunc) *net.TCPConn {
	t.Helper()
	target := httptest.NewServer(upstream)
	t.Cleanup(target.Close)
	proxy, err := NewProxy("fixture", func(_ context.Context, id string) (*Upstream, error) {
		return &Upstream{URL: target.URL + "/mcp/" + id}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(proxy)
	t.Cleanup(server.Close)
	conn, err := net.DialTimeout("tcp", server.Listener.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	return conn.(*net.TCPConn)
}

const proxyHeaders = "Host: 127.0.0.1\r\nAuthorization: Bearer fixture\r\n"

func TestProxyRequestFraming(t *testing.T) {
	conn := proxyConnection(t, func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(r.Body)
		if err != nil {
			t.Error(err)
			return
		}
		fmt.Fprintf(w, "%s %s:%s", r.Method, r.URL.Path, body)
	})
	const wire = "POST /mcp/linear HTTP/1.1\r\n" + proxyHeaders + "Content-Length: 4\r\n\r\nbody" +
		"POST /mcp/x HTTP/1.1\r\n" + proxyHeaders + "Transfer-Encoding: chunked\r\n\r\n4\r\nbody\r\n0\r\n\r\n" +
		"GET /mcp/x HTTP/1.1\r\n" + proxyHeaders + "Content-Length: 0\r\n\r\n"
	if _, err := io.WriteString(conn, wire); err != nil {
		t.Fatal(err)
	}
	reader := bufio.NewReader(conn)
	for _, want := range []string{"POST /mcp/linear:body", "POST /mcp/x:body", "GET /mcp/x:"} {
		resp, err := http.ReadResponse(reader, nil)
		if err != nil {
			t.Fatal(err)
		}
		body, err := io.ReadAll(resp.Body)
		_ = resp.Body.Close()
		if err != nil || resp.StatusCode != 200 || string(body) != want {
			t.Fatalf("want %q got %d %q %v", want, resp.StatusCode, body, err)
		}
	}
}

func TestProxyCleanClose(t *testing.T) {
	conn := proxyConnection(t, func(http.ResponseWriter, *http.Request) { t.Error("unexpected upstream request") })
	if err := conn.CloseWrite(); err != nil {
		t.Fatal(err)
	}
	if n, err := conn.Read(make([]byte, 1)); n != 0 || err != io.EOF {
		t.Fatalf("expected clean close, got %d bytes, %v", n, err)
	}
}

func TestProxyInterimResponse(t *testing.T) {
	conn := proxyConnection(t, func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusContinue)
		w.Header().Set("Connection", "close")
		w.Header().Set("Content-Length", "5")
		_, _ = io.WriteString(w, "hello")
	})
	reader := bufio.NewReader(conn)
	for i := 0; i < 2; i++ {
		if _, err := io.WriteString(conn, "POST /mcp/x HTTP/1.1\r\n"+proxyHeaders+"Content-Length: 0\r\n\r\n"); err != nil {
			t.Fatal(err)
		}
		response, err := http.ReadResponse(reader, nil)
		if err != nil {
			t.Fatal(err)
		}
		body, err := io.ReadAll(response.Body)
		_ = response.Body.Close()
		if err != nil || response.Status != "200 OK" || response.Close || response.Header.Get("Connection") != "" || response.ContentLength != 5 || string(body) != "hello" {
			t.Fatalf("unexpected final response: %s %v %q %v", response.Status, response.Header, body, err)
		}
	}
}

func TestProxyTruncatedStream(t *testing.T) {
	conn := proxyConnection(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/event-stream")
		_, _ = io.WriteString(w, "partial")
		w.(http.Flusher).Flush()
		// Close the upstream without its final chunk.
		panic(http.ErrAbortHandler)
	})
	if _, err := io.WriteString(conn, "POST /mcp/x HTTP/1.1\r\n"+proxyHeaders+"Content-Length: 0\r\n\r\n"); err != nil {
		t.Fatal(err)
	}
	raw, err := io.ReadAll(conn)
	if err != nil {
		t.Fatal(err)
	}
	head, body, ok := strings.Cut(string(raw), "\r\n\r\n")
	if !ok || !strings.HasPrefix(head, "HTTP/1.1 200 OK") || body != "7\r\npartial\r\n" {
		t.Fatalf("unexpected truncated response: %q", raw)
	}
}
