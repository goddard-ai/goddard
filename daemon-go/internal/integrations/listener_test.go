package integrations

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestProxyEndpointSurvivesDaemonRestart(t *testing.T) {
	root := t.TempDir()
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusNoContent)
	}))
	defer upstream.Close()
	resolve := func(context.Context, string) (*Upstream, error) { return &Upstream{URL: upstream.URL}, nil }

	firstListener, firstServer, originalToken, err := ListenProxy(t.Context(), root, resolve)
	if err != nil {
		t.Fatal(err)
	}
	originalAddress := firstListener.Addr().String()
	_ = firstServer.Close()
	if err := firstListener.Close(); err != nil {
		t.Fatal(err)
	}

	listener, server, _, err := ListenProxy(t.Context(), root, resolve)
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	defer server.Close()
	if listener.Addr().String() != originalAddress {
		t.Fatal("proxy changed its address after restart")
	}
	go func() { _ = server.Serve(listener) }()

	request, err := http.NewRequestWithContext(t.Context(), http.MethodGet, "http://"+originalAddress+"/mcp/fixture", nil)
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Authorization", "Bearer "+originalToken)
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	_ = response.Body.Close()
	if response.StatusCode != http.StatusNoContent {
		t.Fatalf("original provider credential failed after restart with status %d", response.StatusCode)
	}
}
