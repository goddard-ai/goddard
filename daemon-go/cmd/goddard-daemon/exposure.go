package main

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"reflect"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
)

type exposureService struct {
	mu      sync.Mutex
	ctx     context.Context
	active  *exposedListener
	config  *backend.ExposureConfig
	handler func(*backend.ExposureConfig) http.Handler
	advert  func(*net.TCPAddr) func()
	listen  func(string, string) (net.Listener, error)
}

func (s *exposureService) set(config *backend.ExposureConfig) (*uint16, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if config == nil {
		if s.active != nil {
			s.active.stop()
			s.active, s.config = nil, nil
		}
		return nil, nil
	}
	if err := s.ctx.Err(); err != nil {
		return nil, err
	}
	if s.active != nil && reflect.DeepEqual(config, s.config) {
		return &s.active.port, nil
	}
	if s.active != nil && config.Port == s.active.port {
		s.active.replace(s.handler(config))
		s.config = config
		return &s.active.port, nil
	}
	listen := s.listen
	if listen == nil {
		listen = net.Listen
	}
	raw, err := listen("tcp4", fmt.Sprintf("0.0.0.0:%d", config.Port))
	if err != nil {
		return nil, fmt.Errorf("could not expose the daemon on port %d: %w", config.Port, err)
	}
	addr := raw.Addr().(*net.TCPAddr)
	next := &exposedListener{Listener: raw, port: uint16(addr.Port), handler: s.handler(config), connections: make(map[*exposedConn]bool)}
	server := &http.Server{Handler: next, BaseContext: func(net.Listener) context.Context { return s.ctx },
		ConnContext: func(ctx context.Context, conn net.Conn) context.Context {
			return context.WithValue(ctx, exposedHandlerKey{}, conn.(*exposedConn).handler)
		}}
	if s.advert != nil {
		next.stopAdvert = s.advert(addr)
	}
	go func() { _ = server.Serve(next) }()
	previous := s.active
	s.active, s.config = next, config
	if previous != nil {
		previous.stop()
	}
	return &next.port, nil
}

type exposedHandlerKey struct{}

type exposedListener struct {
	net.Listener
	mu          sync.Mutex
	port        uint16
	handler     http.Handler
	connections map[*exposedConn]bool
	closed      bool
	stopAdvert  func()
}

type exposedConn struct {
	net.Conn
	owner   *exposedListener
	handler http.Handler
}

func (l *exposedListener) Accept() (net.Conn, error) {
	raw, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.closed {
		_ = raw.Close()
		return nil, net.ErrClosed
	}
	conn := &exposedConn{Conn: raw, owner: l, handler: l.handler}
	l.connections[conn] = true
	return conn, nil
}

func (c *exposedConn) Close() error {
	c.owner.mu.Lock()
	delete(c.owner.connections, c)
	c.owner.mu.Unlock()
	err := c.Conn.Close()
	if errors.Is(err, net.ErrClosed) {
		return nil
	}
	return err
}

func (l *exposedListener) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	handler, _ := r.Context().Value(exposedHandlerKey{}).(http.Handler)
	if handler == nil {
		http.Error(w, "listener unavailable", http.StatusServiceUnavailable)
		return
	}
	handler.ServeHTTP(w, r)
}

func (l *exposedListener) replace(handler http.Handler) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.handler = handler
	l.closeConnectionsLocked()
}

func (l *exposedListener) stop() {
	l.mu.Lock()
	l.closed = true
	_ = l.Listener.Close()
	l.closeConnectionsLocked()
	l.mu.Unlock()
	if l.stopAdvert != nil {
		l.stopAdvert()
	}
}

func (l *exposedListener) closeConnectionsLocked() {
	for conn := range l.connections {
		_ = conn.Conn.Close()
		delete(l.connections, conn)
	}
}
