package backend

import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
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
	if err != nil || len(raw) > 1024*1024 || !providers.ValidCatalogJSON(raw) {
		return nil
	}
	var reg openCodeRegistration
	if json.Unmarshal(raw, &reg) != nil || reg.ID == nil || reg.URL == nil || reg.PID == nil || reg.Password == nil {
		return nil
	}
	return &reg
}

func readOpenCodeRegistration() *openCodeRegistration {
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

// discoverOpenCodeCatalog attaches read-only; it never launches the service.
// Only loopback URLs are accepted so a stale or forged registration cannot
// send the service credential to a remote host.
func discoverOpenCodeCatalog(ctx context.Context, tr providers.Translate) ([]providers.Model, []providers.AgentPreset) {
	reg := readOpenCodeRegistration()
	if reg == nil {
		return nil, nil
	}
	u, err := url.Parse(*reg.URL)
	if err != nil || u.Scheme != "http" || u.User != nil {
		return nil, nil
	}
	host := u.Hostname()
	ip := net.ParseIP(host)
	if host != "localhost" && (ip == nil || !ip.IsLoopback()) {
		return nil, nil
	}
	port := u.Port()
	if port == "" {
		port = "80"
	}
	base := "http://" + net.JoinHostPort(host, port)
	client := &http.Client{Transport: &http.Transport{Proxy: nil}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	defer client.CloseIdleConnections()
	get := func(path string) ([]byte, bool) {
		callCtx, cancel := context.WithTimeout(ctx, 10*time.Second)
		defer cancel()
		request, err := http.NewRequestWithContext(callCtx, "GET", base+path, nil)
		if err != nil {
			return nil, false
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
		raw, err := io.ReadAll(io.LimitReader(response.Body, 4*1024*1024+1))
		if err != nil || len(raw) > 4*1024*1024 || !providers.ValidCatalogJSON(raw) {
			return nil, false
		}
		return raw, true
	}
	info, ok := get("/api/info")
	if !ok {
		return nil, nil
	}
	var identity struct {
		PID     *uint32 `json:"pid"`
		Version *string `json:"version"`
	}
	if json.Unmarshal(info, &identity) != nil || identity.PID == nil || identity.Version == nil || *identity.PID != *reg.PID || reg.Version != nil && *identity.Version != *reg.Version {
		return nil, nil
	}
	var models []providers.Model
	var presets []providers.AgentPreset
	if raw, ok := get("/api/model"); ok {
		models, _ = providers.ParseOpenCodeModels(raw, tr)
	}
	if raw, ok := get("/api/agent"); ok {
		if values, valid := providers.ParseOpenCodePresets(raw); valid {
			presets = values
		}
	}
	return models, presets
}
