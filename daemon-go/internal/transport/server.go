package transport

import (
	"context"
	"fmt"
	"net/http"
	"time"

	"github.com/gorilla/websocket"
)

const MaxWireMessageBytes = 48 * 1024 * 1024

// HelloCapabilities describes services actually provided by the owning daemon.
type HelloCapabilities struct {
	DaemonVersion              string
	DaemonCommit               *string
	AgentCLIAvailable          bool
	TaskViewsAvailable         bool
	TranscriptWindowsAvailable bool
	LandingQueueAvailable      bool
	LandingReceiptsAvailable   bool
}

// PairDecision is returned by the pairing service after the pending reply.
type PairDecision struct {
	Granted        bool
	Token          string
	DaemonName     string
	DeclineMessage string
}

// ConnectionHandler owns dispatch and event streaming after successful hello.
// It must enforce agent command scope and exclude agent connections from the
// event hub. It returns only when the connection is finished.
type ConnectionHandler func(context.Context, *websocket.Conn, Admission)

// Server implements the WebSocket admission portion of the daemon transport.
// The caller supplies the persistent credential and pairing services and the
// authenticated connection handler. This is not a complete daemon server.
type Server struct {
	ProtocolVersion uint32
	PrimaryToken    string
	AllowedOrigins  map[string]struct{}
	Credentials     CredentialLookup
	Capabilities    HelloCapabilities
	Pair            func(context.Context, string) PairDecision
	Handle          ConnectionHandler
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if rejection := ValidateHandshake(r, s.AllowedOrigins); rejection != nil {
		w.WriteHeader(rejection.Status)
		_, _ = w.Write([]byte(rejection.Message))
		return
	}
	if s.Pair == nil || s.Handle == nil {
		http.Error(w, "daemon transport is not initialized", http.StatusServiceUnavailable)
		return
	}
	upgrader := websocket.Upgrader{CheckOrigin: func(*http.Request) bool { return true }} // Already checked above.
	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()
	conn.SetReadLimit(MaxHandshakeMessageBytes)
	if err := conn.SetReadDeadline(time.Now().Add(5 * time.Second)); err != nil {
		return
	}
	var payload []byte
	for {
		kind, message, err := conn.ReadMessage()
		if err != nil {
			return
		}
		if kind == websocket.TextMessage {
			payload = message
			break
		}
	}
	first, err := DecodeFirstMessage(payload)
	if err != nil {
		return
	}
	if err := conn.SetReadDeadline(time.Time{}); err != nil {
		return
	}
	if pair := first.PairRequest; pair != nil {
		if pair.ProtocolVersion != s.ProtocolVersion {
			_ = conn.WriteJSON(map[string]any{"type": "pairDeclined", "message": fmt.Sprintf("protocol %d is unsupported; expected %d", pair.ProtocolVersion, s.ProtocolVersion)})
			return
		}
		if conn.WriteJSON(map[string]any{"type": "pairPending"}) != nil {
			return
		}
		result := s.Pair(r.Context(), pair.DeviceName)
		if !result.Granted {
			_ = conn.WriteJSON(map[string]any{"type": "pairDeclined", "message": result.DeclineMessage})
		} else {
			_ = conn.WriteJSON(map[string]any{"type": "pairGranted", "token": result.Token, "daemonName": result.DaemonName})
		}
		return
	}
	admission, rejected := AdmitHello(*first.Hello, s.ProtocolVersion, s.PrimaryToken, s.Credentials)
	if rejected != nil {
		_ = conn.WriteJSON(map[string]any{"type": "rejected", "message": rejected.Message})
		return
	}
	hello := struct {
		Type                       string  `json:"type"`
		ProtocolVersion            uint32  `json:"protocolVersion"`
		DaemonVersion              string  `json:"daemonVersion"`
		DaemonCommit               *string `json:"daemonCommit"`
		AgentCLIAvailable          bool    `json:"agentCliAvailable"`
		TaskViewsAvailable         bool    `json:"taskViewsAvailable"`
		TranscriptWindowsAvailable bool    `json:"transcriptWindowsAvailable"`
		LandingQueueAvailable      bool    `json:"landingQueueAvailable"`
		LandingReceiptsAvailable   bool    `json:"landingReceiptsAvailable"`
	}{"hello", s.ProtocolVersion, s.Capabilities.DaemonVersion, s.Capabilities.DaemonCommit, s.Capabilities.AgentCLIAvailable, s.Capabilities.TaskViewsAvailable, s.Capabilities.TranscriptWindowsAvailable, s.Capabilities.LandingQueueAvailable, s.Capabilities.LandingReceiptsAvailable}
	if conn.WriteJSON(hello) != nil {
		return
	}
	conn.SetReadLimit(MaxWireMessageBytes)
	s.Handle(r.Context(), conn, admission)
}
