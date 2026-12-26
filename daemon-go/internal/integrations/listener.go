package integrations

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ListenProxy reuses the loopback port recorded for this daemon data directory.
// A surviving provider retains its original URL across daemon restarts.
func ListenProxy(ctx context.Context, root string, resolve func(context.Context, string) (*Upstream, error)) (*net.TCPListener, *http.Server, string, error) {
	path := filepath.Join(root, "integration-proxy-endpoint.json")
	address := &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)}
	var saved struct {
		Port  int    `json:"port"`
		Token string `json:"token"`
	}
	raw, err := os.ReadFile(path)
	switch {
	case err == nil:
		if json.Unmarshal(raw, &saved) != nil || saved.Port < 1 || saved.Port > 65535 || saved.Token == "" {
			return nil, nil, "", errors.New("invalid saved integration proxy endpoint")
		}
		address.Port = saved.Port
	case !errors.Is(err, os.ErrNotExist):
		return nil, nil, "", err
	}
	listener, err := net.ListenTCP("tcp4", address)
	if err != nil {
		return nil, nil, "", err
	}
	if address.Port == 0 {
		var random [32]byte
		if _, err := rand.Read(random[:]); err != nil {
			_ = listener.Close()
			return nil, nil, "", err
		}
		saved.Token = "gmi" + hex.EncodeToString(random[:])
		saved.Port = listener.Addr().(*net.TCPAddr).Port
		encoded, err := json.Marshal(saved)
		if err != nil {
			_ = listener.Close()
			return nil, nil, "", err
		}
		if err := storage.SaveIntegrationProxyEndpoint(path, encoded); err != nil {
			_ = listener.Close()
			return nil, nil, "", err
		}
	}
	proxy, err := NewProxy(saved.Token, resolve)
	if err != nil {
		_ = listener.Close()
		return nil, nil, "", err
	}
	server := &http.Server{
		Handler: proxy, MaxHeaderBytes: 64 * 1024, ReadHeaderTimeout: 5 * time.Second,
		BaseContext: func(net.Listener) context.Context { return ctx },
	}
	return listener, server, saved.Token, nil
}
