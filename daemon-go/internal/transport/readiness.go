package transport

// CurrentProtocolVersion is the client protocol used for both listener
// readiness and WebSocket handshakes.
const CurrentProtocolVersion = 21

// DaemonReady is the first stdout record consumed by daemon supervisors.
// Emit it only after the listener and the daemon backend are initialized.
type DaemonReady struct {
	Address         string `json:"address"`
	ProtocolVersion int    `json:"protocolVersion"`
	PID             int    `json:"pid"`
}
