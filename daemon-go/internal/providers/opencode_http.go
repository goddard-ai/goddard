package providers

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

type openCodeRegistration struct {
	ID       *string `json:"id"`
	Version  *string `json:"version"`
	URL      *string `json:"url"`
	PID      *uint32 `json:"pid"`
	Password *string `json:"password"`
}

// openCodeRegistrationAt reads only the descriptor. Its password must never
// be included in an error, log, or serialized response.
func openCodeRegistrationAt(path string) *openCodeRegistration {
	file, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer file.Close()
	raw, err := io.ReadAll(io.LimitReader(file, 1024*1024+1))
	if err != nil || len(raw) > 1024*1024 || !ValidCatalogJSON(raw) {
		return nil
	}
	var reg openCodeRegistration
	if json.Unmarshal(raw, &reg) != nil || reg.ID == nil || reg.URL == nil || reg.PID == nil || reg.Password == nil {
		return nil
	}
	return &reg
}

func ReadOpenCodeRegistration() *openCodeRegistration {
	state := os.Getenv("XDG_STATE_HOME")
	if state == "" {
		if home, err := os.UserHomeDir(); err == nil {
			state = filepath.Join(home, ".local", "state")
		} else {
			state = filepath.Join(".local", "state")
		}
	}
	dir := filepath.Join(state, "opencode")
	if reg := openCodeRegistrationAt(filepath.Join(dir, "service.json")); reg != nil {
		return reg
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var names []string
	for _, entry := range entries {
		name := entry.Name()
		if strings.HasPrefix(name, "service-") && strings.HasSuffix(name, ".json") {
			names = append(names, name)
		}
	}
	sort.Strings(names)
	for _, name := range names {
		if reg := openCodeRegistrationAt(filepath.Join(dir, name)); reg != nil {
			return reg
		}
	}
	return nil
}

// Verify the registered process before sending
// requests. Never forward credentials beyond the registered loopback host.
type OpenCodeClient struct {
	Request func(string, string, []byte, int64) ([]byte, bool)
	Close   func()
	Events  func(context.Context) (io.ReadCloser, error)
}

const openCodeCatalogLimit = 4 << 20

func AttachOpenCode(ctx context.Context) *OpenCodeClient {
	reg := ReadOpenCodeRegistration()
	if reg == nil {
		return nil
	}
	u, err := url.Parse(*reg.URL)
	if err != nil || u.Scheme != "http" || u.User != nil {
		return nil
	}
	host := u.Hostname()
	ip := net.ParseIP(host)
	if host != "localhost" && (ip == nil || !ip.IsLoopback()) {
		return nil
	}
	port := u.Port()
	if port == "" {
		port = "80"
	}
	base := "http://" + net.JoinHostPort(host, port)
	client := &http.Client{Transport: &http.Transport{Proxy: nil}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

	call := func(method, path string, body []byte, limit int64) ([]byte, bool) {
		timeout := 10 * time.Second
		if method == http.MethodPost {
			timeout = 120 * time.Second
		}
		callCtx, cancel := context.WithTimeout(ctx, timeout)
		defer cancel()
		request, err := http.NewRequestWithContext(callCtx, method, base+path, bytes.NewReader(body))
		if err != nil {
			return nil, false
		}
		if body != nil {
			request.Header.Set("Content-Type", "application/json")
		}
		request.SetBasicAuth("opencode", *reg.Password)
		response, err := client.Do(request)
		if err != nil {
			return nil, false
		}
		defer response.Body.Close()
		if response.StatusCode < 200 || response.StatusCode >= 300 {
			return nil, false
		}
		if response.StatusCode == http.StatusNoContent && method != http.MethodGet {
			return []byte("null"), true
		}
		raw, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
		if err != nil || int64(len(raw)) > limit || !ValidCatalogJSON(raw) {
			return nil, false
		}
		return raw, true
	}
	info, ok := call(http.MethodGet, "/api/info", nil, openCodeCatalogLimit)
	if !ok {
		client.CloseIdleConnections()
		return nil
	}
	var identity struct {
		PID     *uint32 `json:"pid"`
		Version *string `json:"version"`
	}
	if json.Unmarshal(info, &identity) != nil || identity.PID == nil || identity.Version == nil || *identity.PID != *reg.PID || reg.Version != nil && *identity.Version != *reg.Version {
		client.CloseIdleConnections()
		return nil
	}
	events := func(streamCtx context.Context) (io.ReadCloser, error) {
		req, err := http.NewRequestWithContext(streamCtx, http.MethodGet, base+"/api/event", nil)
		if err != nil {
			return nil, err
		}
		req.SetBasicAuth("opencode", *reg.Password)
		req.Header.Set("Accept", "text/event-stream")
		resp, err := client.Do(req)
		if err != nil {
			return nil, errors.New("OpenCode event stream unavailable")
		}
		if resp.StatusCode != http.StatusOK {
			_ = resp.Body.Close()
			return nil, errors.New("OpenCode event subscription refused")
		}
		return resp.Body, nil
	}
	return &OpenCodeClient{Request: call, Close: client.CloseIdleConnections, Events: events}
}

func ValidOpenCodeSession(id string) bool {
	if !strings.HasPrefix(id, "ses_") || len(id) <= 4 {
		return false
	}
	for _, r := range id {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '_' || r == '-') {
			return false
		}
	}
	return true
}
