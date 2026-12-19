package integrations

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestProxyUnreachableUpstreamReturnsFramedJSON(t *testing.T) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	address := listener.Addr().String()
	if err = listener.Close(); err != nil {
		t.Fatal(err)
	}
	proxy, err := NewProxy("fixture-token", func(context.Context, string) (*Upstream, error) {
		return &Upstream{URL: "http://" + address}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(proxy)
	defer server.Close()
	req, err := http.NewRequest("POST", server.URL+"/mcp/fixture", strings.NewReader(`{"jsonrpc":"2.0","id":1}`))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer fixture-token")
	client := &http.Client{Timeout: 5 * time.Second}
	response, err := client.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer response.Body.Close()
	body, err := io.ReadAll(response.Body)
	if err != nil {
		t.Fatal(err)
	}
	var result map[string]any
	if response.StatusCode != http.StatusBadGateway || response.ContentLength != int64(len(body)) || json.Unmarshal(body, &result) != nil || result["error"] == nil {
		t.Fatalf("unexpected upstream failure: status=%d length=%d body=%q", response.StatusCode, response.ContentLength, body)
	}
}

func TestProxyStreamsChunkedSSEOnReusedConnection(t *testing.T) {
	const event = "data: " + `{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}` + "\n\n"
	const requestBody = `{"jsonrpc":"2.0","id":1}`
	var calls atomic.Int32
	release := make(chan struct{})
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		w.Header().Set("Content-Type", "text/event-stream")
		_, _ = io.WriteString(w, event)
		w.(http.Flusher).Flush()
		select {
		case <-release:
		case <-r.Context().Done():
		}
	}))
	defer upstream.Close()
	proxy, err := NewProxy("fixture-token", func(context.Context, string) (*Upstream, error) {
		return &Upstream{URL: upstream.URL}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(proxy)
	defer server.Close()
	conn, err := net.DialTimeout("tcp", server.Listener.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(10 * time.Second))
	reader := bufio.NewReader(conn)
	for i := 0; i < 2; i++ {
		if _, err := fmt.Fprintf(conn, "POST /mcp/fixture HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer fixture-token\r\nContent-Length: %d\r\n\r\n%s", len(requestBody), requestBody); err != nil {
			t.Fatal(err)
		}
		var head strings.Builder
		transferHeaders := 0
		for {
			line, err := reader.ReadString('\n')
			if err != nil {
				t.Fatal(err)
			}
			head.WriteString(line)
			if name, _, ok := strings.Cut(line, ":"); ok && strings.EqualFold(name, "transfer-encoding") {
				transferHeaders++
			}
			if line == "\r\n" {
				break
			}
		}
		if transferHeaders != 1 {
			t.Fatalf("response %d has %d transfer-encoding headers: %s", i, transferHeaders, head.String())
		}
		reader = bufio.NewReader(io.MultiReader(strings.NewReader(head.String()), reader))
		response, err := http.ReadResponse(reader, nil)
		if err != nil {
			t.Fatal(err)
		}
		body := make([]byte, len(event))
		_, err = io.ReadFull(response.Body, body)
		if err != nil || string(body) != event {
			t.Fatalf("response %d did not stream before upstream completion: %q %v", i, body, err)
		}
		select {
		case release <- struct{}{}:
		case <-time.After(3 * time.Second):
			t.Fatal("upstream did not await release")
		}
		rest, err := io.ReadAll(response.Body)
		_ = response.Body.Close()
		if err != nil || len(rest) != 0 || response.StatusCode != 200 || len(response.TransferEncoding) != 1 || response.TransferEncoding[0] != "chunked" {
			t.Fatalf("response %d: status=%d encoding=%v remaining=%q err=%v", i, response.StatusCode, response.TransferEncoding, rest, err)
		}
	}
	if calls.Load() != 2 {
		t.Fatalf("upstream received %d requests", calls.Load())
	}
}

func TestProxyGrantsAndCredentialBoundary(t *testing.T) {
	var calls atomic.Int32
	release := make(chan struct{})
	defer func() {
		select {
		case <-release:
		default:
			close(release)
		}
	}()
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		body, _ := io.ReadAll(r.Body)
		if r.Header.Get("Authorization") != "Bearer synthetic-upstream" || r.Header.Get("X-Test") != "value" || string(body) != "payload" {
			t.Error("incorrect upstream request")
		}
		w.Header().Set("Content-Type", "text/event-stream")
		_, _ = io.WriteString(w, "data: first\n\n")
		w.(http.Flusher).Flush()
		select {
		case <-release:
		case <-r.Context().Done():
		}
	}))
	defer upstream.Close()
	proxy, err := NewProxy("synthetic-master", func(_ context.Context, id string) (*Upstream, error) {
		if id != "allowed" {
			return nil, nil
		}
		return &Upstream{URL: upstream.URL, Headers: http.Header{"Authorization": []string{"Bearer synthetic-upstream"}}}, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(proxy)
	defer server.Close()
	client := &http.Client{Timeout: 5 * time.Second}
	send := func(token, path string) *http.Response {
		t.Helper()
		req, err := http.NewRequest("POST", server.URL+path, strings.NewReader("payload"))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Authorization", "Bearer "+token)
		req.Header.Set("X-Test", "value")
		response, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		return response
	}
	scoped, err := proxy.Scope("task", []string{"allowed"}, true)
	if err != nil {
		t.Fatal(err)
	}
	for _, item := range []struct {
		token, path string
		status      int
	}{
		{"wrong", "/mcp/allowed", 401}, {scoped, "/mcp/denied", 401}, {"synthetic-master", "/mcp/missing", 404}, {scoped, "/elsewhere", 404},
	} {
		response := send(item.token, item.path)
		_ = response.Body.Close()
		if response.StatusCode != item.status {
			t.Fatalf("unexpected status: %d", response.StatusCode)
		}
	}
	if calls.Load() != 0 {
		t.Fatal("denied request reached upstream")
	}
	response := send(scoped, "/mcp/allowed")
	event, err := bufio.NewReader(response.Body).ReadString('\n')
	close(release)
	_ = response.Body.Close()
	if response.StatusCode != 200 || err != nil || event != "data: first\n" {
		t.Fatal("event stream failed")
	}
	replacement, err := proxy.Scope("task", []string{"allowed"}, true)
	if err != nil {
		t.Fatal(err)
	}
	old := send(scoped, "/mcp/allowed")
	_ = old.Body.Close()
	if old.StatusCode != 401 {
		t.Fatal("replaced token remained valid")
	}
	proxy.RevokeTask("task")
	revoked := send(replacement, "/mcp/allowed")
	_ = revoked.Body.Close()
	if revoked.StatusCode != 401 {
		t.Fatal("revoked token remained valid")
	}
	disabled, err := proxy.Scope("task", []string{"allowed"}, false)
	if err != nil {
		t.Fatal(err)
	}
	denied := send(disabled, "/mcp/allowed")
	_ = denied.Body.Close()
	if denied.StatusCode != 401 {
		t.Fatal("disabled integration was granted")
	}
}

func TestProxyDoesNotFollowRedirects(t *testing.T) {
	var reached atomic.Bool
	target := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { reached.Store(true) }))
	defer target.Close()
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target.URL, http.StatusTemporaryRedirect)
	}))
	defer upstream.Close()
	proxy, err := NewProxy("master", func(context.Context, string) (*Upstream, error) { return &Upstream{URL: upstream.URL}, nil })
	if err != nil {
		t.Fatal(err)
	}
	request := httptest.NewRequest("GET", "/mcp/server", nil)
	request.Header.Set("Authorization", "Bearer master")
	response := httptest.NewRecorder()
	proxy.ServeHTTP(response, request)
	if response.Code != http.StatusTemporaryRedirect || reached.Load() {
		t.Fatal("proxy followed upstream redirect")
	}
}
