// Package integrations contains experimental daemon integration services.
package integrations

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"
	"sync"
)

const maxBodyBytes = 32 * 1024 * 1024

// Upstream contains sensitive configuration and must not be logged.
type Upstream struct {
	URL     string
	Headers http.Header
}

type grant struct {
	scope *ManagedMCP
	task  string
	ids   map[string]struct{}
}

// Proxy forwards requests after checking the install or task-scoped token.
// Resolve must read the current settings and may return nil for an absent or
// stdio endpoint. It must not expose credentials in error messages.
type Proxy struct {
	master  string
	resolve func(context.Context, string) (*Upstream, error)
	client  *http.Client
	mu      sync.RWMutex
	grants  map[string]grant
}

func NewProxy(master string, resolve func(context.Context, string) (*Upstream, error)) (*Proxy, error) {
	if master == "" || resolve == nil {
		return nil, errors.New("integration proxy is not configured")
	}
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.DisableCompression = true
	return &Proxy{master: master, resolve: resolve, grants: make(map[string]grant), client: &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}, nil
}

// Scope replaces all earlier tokens for the task. Disabled integrations get a
// token with no grants, so inherited HTTP endpoints cannot bypass permissions.
func (p *Proxy) Scope(task string, ids []string, enabled bool) (string, error) {
	if task == "" {
		return "", errors.New("task identity is required")
	}
	var random [32]byte
	if _, err := rand.Read(random[:]); err != nil {
		return "", err
	}
	token := "gms" + hex.EncodeToString(random[:])
	allowed := make(map[string]struct{})
	if enabled {
		for _, id := range ids {
			allowed[id] = struct{}{}
		}
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	for old, item := range p.grants {
		if item.task == task {
			delete(p.grants, old)
		}
	}
	p.grants[token] = grant{task: task, ids: allowed}
	return token, nil
}

func (p *Proxy) RevokeTask(task string) {
	p.mu.Lock()
	defer p.mu.Unlock()
	for token, item := range p.grants {
		if item.task == task {
			delete(p.grants, token)
		}
	}
}

func (p *Proxy) permits(token, id string) bool {
	return p.authorized(context.Background(), token, id)
}

func (p *Proxy) authorized(ctx context.Context, token, id string) bool {
	if token == p.master {
		return true
	}
	p.mu.RLock()
	item, ok := p.grants[token]
	p.mu.RUnlock()
	if !ok {
		return false
	}
	if _, ok = item.ids[id]; !ok {
		return false
	}
	if item.scope != nil {
		if !item.scope.current(ctx, id) {
			return false
		}
		p.mu.RLock()
		defer p.mu.RUnlock()
		return p.grants[token].scope == item.scope
	}
	return true
}

var skipHeaders = map[string]bool{"authorization": true, "connection": true, "content-length": true, "host": true, "keep-alive": true, "proxy-authenticate": true, "proxy-authorization": true, "te": true, "trailer": true, "transfer-encoding": true, "upgrade": true}

func writeError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	body, _ := json.Marshal(map[string]string{"error": message})
	_, _ = w.Write(body)
}

func (p *Proxy) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(io.LimitReader(r.Body, maxBodyBytes+1))
	if err != nil {
		writeError(w, http.StatusBadRequest, "malformed request")
		return
	}
	if len(body) > maxBodyBytes {
		writeError(w, http.StatusRequestEntityTooLarge, "body too large")
		return
	}
	path := r.RequestURI
	id, ok := strings.CutPrefix(path, "/mcp/")
	id = strings.TrimRight(id, "/")
	if !ok || id == "" || strings.Contains(id, "/") {
		writeError(w, http.StatusNotFound, "unknown integration endpoint")
		return
	}
	authorization := r.Header.Get("Authorization")
	token, ok := strings.CutPrefix(authorization, "Bearer ")
	if !ok || !p.authorized(r.Context(), token, id) {
		writeError(w, http.StatusUnauthorized, "missing token or integration not granted")
		return
	}
	upstream, err := p.resolve(r.Context(), id)
	if err != nil {
		writeError(w, http.StatusBadGateway, "upstream unavailable")
		return
	}
	if upstream == nil {
		writeError(w, http.StatusNotFound, "integration is not connected")
		return
	}
	request, err := http.NewRequestWithContext(r.Context(), r.Method, upstream.URL, bytes.NewReader(body))
	if err != nil {
		writeError(w, http.StatusBadGateway, "upstream request failed")
		return
	}
	for name, values := range r.Header {
		if !skipHeaders[strings.ToLower(name)] {
			for _, value := range values {
				request.Header.Add(name, value)
			}
		}
	}
	for name, values := range upstream.Headers {
		for _, value := range values {
			request.Header.Add(name, value)
		}
	}
	response, err := p.client.Do(request)
	if err != nil {
		writeError(w, http.StatusBadGateway, "upstream request failed")
		return
	}
	defer response.Body.Close()
	for name, values := range response.Header {
		lower := strings.ToLower(name)
		if lower == "connection" || lower == "keep-alive" || lower == "transfer-encoding" {
			continue
		}
		for _, value := range values {
			w.Header().Add(name, value)
		}
	}
	w.WriteHeader(response.StatusCode)
	if f, ok := w.(http.Flusher); ok {
		f.Flush()
	}
	buf := make([]byte, 8192)
	for {
		n, readErr := response.Body.Read(buf)
		if n > 0 {
			if _, err := w.Write(buf[:n]); err != nil {
				return
			}
			if f, ok := w.(http.Flusher); ok {
				f.Flush()
			}
		}
		if readErr != nil {
			if readErr != io.EOF {
				panic(http.ErrAbortHandler)
			}
			return
		}
	}
}
