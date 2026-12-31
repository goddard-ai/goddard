// Package runtimeipc implements the private stable-runtime controller wire.
// It is not a provider driver or a complete daemon/runtime integration.
package runtimeipc

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"slices"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const MaxFrameBytes = 8 * 1024 * 1024
const ProtocolVersion = 1
const AgentSteerFenceCapability = "agent-steer-fence-v1"

type ClientHello struct {
	ProtocolMin  uint32   `json:"protocolMin"`
	ProtocolMax  uint32   `json:"protocolMax"`
	Capabilities []string `json:"capabilities"`
	Build        *string  `json:"build,omitempty"`
}

func CurrentHello() ClientHello {
	return ClientHello{ProtocolMin: ProtocolVersion, ProtocolMax: ProtocolVersion, Capabilities: []string{}}
}

// AgentSteerGuardedHello opts into the host's controller-fence contract.
// It does not by itself authorize enabling steering on older host binaries.
func AgentSteerGuardedHello() ClientHello {
	hello := CurrentHello()
	hello.Capabilities = append(hello.Capabilities, AgentSteerFenceCapability)
	return hello
}

const AgentSteerCapability = "agent-steer-v1"

// AgentPromptHello enables steering only after host discovery. Older hosts
// retain their normal prompt and queue paths.
func AgentPromptHello(host Hello) ClientHello {
	if !slices.Contains(host.Capabilities, AgentSteerFenceCapability) || !slices.Contains(host.Capabilities, "agent-steer-ready-v1") {
		return CurrentHello()
	}
	hello := AgentSteerGuardedHello()
	hello.Capabilities = append(hello.Capabilities, AgentSteerCapability)
	return hello
}

// HostExecutables carries trusted startup selections. A live host keeps
// its existing providers and never adopts a new executable on reconnect.
type HostExecutables struct {
	Bridge, Muse, OpenCode, DeepSeek, Copilot, Pi, OhMyPi, Amp, Claude, Antigravity, Cursor, Devin, Grok, Goose, Droid, Fx, Kimi string
}

type Hello struct {
	Protocol        uint32            `json:"protocol"`
	ProtocolMin     uint32            `json:"protocolMin"`
	ProtocolMax     uint32            `json:"protocolMax"`
	RuntimeBuild    string            `json:"runtimeBuild"`
	AdapterVersions map[string]string `json:"adapterVersions"`
	Namespace       string            `json:"namespace"`
	RuntimeInstance string            `json:"runtimeInstance"`
	Recovery        json.RawMessage   `json:"recovery"`
	Capabilities    []string          `json:"capabilities"`
}
type ControlGrant struct {
	Epoch                  uint64 `json:"epoch"`
	RetryWindowID          string `json:"retryWindowId"`
	RetryWindowExpiresAtMS uint64 `json:"retryWindowExpiresAtMs"`
}
type Endpoint struct {
	Namespace       string  `json:"namespace"`
	Instance        string  `json:"instance"`
	Socket          string  `json:"socket"`
	PID             uint32  `json:"pid"`
	EmergencySocket *string `json:"emergencySocket"`
}

// HostError is a host decision, distinct from an I/O failure. Callers must
// reconcile uncertain commands rather than automatically resending them.
type HostError struct {
	Code   string
	Detail json.RawMessage
}

func (e *HostError) Error() string { return "runtime host rejected request: " + e.Code }

// Client serializes requests on one authenticated stream. Any framing or I/O
// failure closes it because a partially read response cannot be resynchronized.
type Client struct {
	mu           sync.Mutex
	conn         *net.UnixConn
	closed       bool
	owner        *SharedController
	capabilities []string
}

func writeFrame(w io.Writer, value any) error {
	data, err := json.Marshal(value)
	if err != nil {
		return err
	}
	if len(data) > MaxFrameBytes {
		return errors.New("runtime frame exceeds maximum size")
	}
	var prefix [4]byte
	binary.BigEndian.PutUint32(prefix[:], uint32(len(data)))
	if err = writeAll(w, prefix[:]); err != nil {
		return err
	}
	return writeAll(w, data)
}
func writeAll(w io.Writer, data []byte) error {
	for len(data) > 0 {
		n, err := w.Write(data)
		if err != nil {
			return err
		}
		if n <= 0 {
			return io.ErrShortWrite
		}
		data = data[n:]
	}
	return nil
}
func readFrame(r io.Reader) (json.RawMessage, error) {
	var prefix [4]byte
	if _, err := io.ReadFull(r, prefix[:]); err != nil {
		return nil, err
	}
	size := binary.BigEndian.Uint32(prefix[:])
	if size > MaxFrameBytes {
		return nil, errors.New("runtime frame exceeds maximum size")
	}
	payload := make([]byte, size)
	if _, err := io.ReadFull(r, payload); err != nil {
		return nil, err
	}
	if !json.Valid(payload) {
		return nil, errors.New("invalid runtime JSON frame")
	}
	return payload, nil
}

// DialController verifies the private namespace record and peer UID before
// sending the credential, then verifies the live instance and namespace.
// The credential is never included in returned error text.
func DialController(ctx context.Context, root, credential string, hello ClientHello) (*Client, Hello, error) {
	return dialPrivileged(ctx, root, credential, 0, hello, "controller")
}

// DialService binds a separate service connection to the controller epoch.
func DialService(ctx context.Context, root, credential string, epoch uint64, hello ClientHello) (*Client, Hello, error) {
	return dialPrivileged(ctx, root, credential, epoch, hello, "service")
}

func dialPrivileged(ctx context.Context, root, credential string, epoch uint64, hello ClientHello, role string) (*Client, Hello, error) {
	var empty Hello
	if credential == "" {
		return nil, empty, errors.New("runtime controller credential is empty")
	}
	if hello.Capabilities == nil {
		hello.Capabilities = []string{}
	}
	endpoint, err := ReadEndpoint(root)
	if err != nil {
		return nil, empty, err
	}
	var dialer net.Dialer
	raw, err := dialer.DialContext(ctx, "unix", endpoint.Socket)
	if err != nil {
		return nil, empty, fmt.Errorf("runtime socket: %w", err)
	}
	conn, ok := raw.(*net.UnixConn)
	if !ok {
		raw.Close()
		return nil, empty, errors.New("invalid runtime socket")
	}
	client := &Client{conn: conn}
	fail := func(err error) (*Client, Hello, error) { conn.Close(); return nil, empty, err }
	same, err := sameUser(conn)
	if err != nil {
		return fail(err)
	}
	if !same {
		return fail(errors.New("runtime socket peer is not the current user"))
	}
	auth := map[string]any{"role": role, "credential": credential, "client": hello}
	if role == "service" {
		auth["epoch"] = epoch
	}
	request := map[string]any{"namespace": endpoint.Namespace, "auth": auth}
	response, err := client.call(ctx, request, "hello")
	if err != nil {
		return fail(err)
	}
	var value struct {
		Hello Hello `json:"hello"`
	}
	if err = json.Unmarshal(response, &value); err != nil || !validHello(response) {
		return fail(errors.New("invalid runtime hello"))
	}
	actual, err := wireuuid.Normalize(value.Hello.RuntimeInstance)
	if err != nil || actual != endpoint.Instance || value.Hello.Namespace != endpoint.Namespace {
		return fail(errors.New("runtime endpoint identity mismatch"))
	}
	if value.Hello.Protocol < hello.ProtocolMin || value.Hello.Protocol > hello.ProtocolMax {
		return fail(errors.New("runtime protocol mismatch"))
	}
	for _, required := range hello.Capabilities {
		if !slices.Contains(value.Hello.Capabilities, required) {
			return fail(errors.New("required runtime capability unavailable"))
		}
	}
	client.capabilities = append([]string(nil), value.Hello.Capabilities...)
	return client, value.Hello, nil
}

func validHello(response json.RawMessage) bool {
	var envelope struct {
		Hello struct {
			Protocol        *uint32         `json:"protocol"`
			Namespace       *string         `json:"namespace"`
			RuntimeInstance *string         `json:"runtimeInstance"`
			Recovery        json.RawMessage `json:"recovery"`
		} `json:"hello"`
	}
	if json.Unmarshal(response, &envelope) != nil || envelope.Hello.Protocol == nil || envelope.Hello.Namespace == nil || envelope.Hello.RuntimeInstance == nil {
		return false
	}
	var recovery struct {
		State    string  `json:"state"`
		Sessions *uint64 `json:"sessions"`
	}
	if json.Unmarshal(envelope.Hello.Recovery, &recovery) != nil {
		return false
	}
	return recovery.State == "fresh" || recovery.State == "clean" || (recovery.State == "interrupted" && recovery.Sessions != nil)
}

// SupportsCapability reports a capability advertised by this authenticated
// host instance. Task streams share the owning controller's initial hello.
func (c *Client) SupportsCapability(capability string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.owner != nil {
		return slices.Contains(c.owner.hostCapabilities, capability)
	}
	return slices.Contains(c.capabilities, capability)
}

func (c *Client) call(ctx context.Context, request any, expected string) (json.RawMessage, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		return nil, errors.New("runtime connection is closed")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if c.owner != nil {
		stream, release, err := c.owner.leaseTaskStream(ctx)
		if err != nil {
			return nil, err
		}
		defer release()
		raw, err := stream.call(ctx, request, expected)
		if stream.closed {
			// A transport failure can leave an operation's outcome unknown.
			// Fence this task handle just as a damaged dedicated stream was
			// fenced; recovery must reconcile before using a new handle.
			c.closed = true
		}
		return raw, err
	}
	if expected == "pendingRequestSet" && !slices.Contains(c.capabilities, "pending-request-set-v1") {
		return nil, errors.New("runtime pending request snapshots are unavailable")
	}
	deadline := time.Now().Add(35 * time.Second)
	if d, ok := ctx.Deadline(); ok && d.Before(deadline) {
		deadline = d
	}
	if err := c.conn.SetReadDeadline(deadline); err != nil {
		return nil, err
	}
	writeDeadline := time.Now().Add(5 * time.Second)
	if deadline.Before(writeDeadline) {
		writeDeadline = deadline
	}
	if err := c.conn.SetWriteDeadline(writeDeadline); err != nil {
		return nil, err
	}
	done := make(chan struct{})
	stop := context.AfterFunc(ctx, func() { _ = c.conn.SetDeadline(time.Now()); close(done) })
	defer func() {
		if !stop() {
			<-done
		}
	}()
	if err := writeFrame(c.conn, request); err != nil {
		c.closed = true
		_ = c.conn.Close()
		return nil, err
	}
	raw, err := readFrame(c.conn)
	if err != nil {
		c.closed = true
		_ = c.conn.Close()
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return nil, err
	}
	var envelope struct {
		Response string          `json:"response"`
		Error    json.RawMessage `json:"error"`
	}
	if json.Unmarshal(raw, &envelope) != nil || envelope.Response == "" {
		c.closed = true
		_ = c.conn.Close()
		return nil, errors.New("invalid runtime response")
	}
	if envelope.Response == "error" {
		var host struct {
			Error  string          `json:"error"`
			Detail json.RawMessage `json:"detail"`
		}
		if json.Unmarshal(envelope.Error, &host) != nil || host.Error == "" {
			c.closed = true
			_ = c.conn.Close()
			return nil, errors.New("invalid runtime host error")
		}
		return nil, &HostError{Code: host.Error, Detail: host.Detail}
	}
	if envelope.Response != expected {
		c.closed = true
		_ = c.conn.Close()
		return nil, errors.New("unexpected runtime response")
	}
	return raw, nil
}
func (c *Client) AcquireControl(ctx context.Context, hello ClientHello) (ControlGrant, error) {
	if hello.Capabilities == nil {
		hello.Capabilities = []string{}
	}
	var value struct {
		Grant ControlGrant `json:"grant"`
	}
	raw, err := c.call(ctx, map[string]any{"op": "acquireControl", "client": hello}, "control")
	if err != nil {
		return value.Grant, err
	}
	var required struct {
		Grant struct {
			Epoch         *uint64 `json:"epoch"`
			RetryWindowID *string `json:"retryWindowId"`
			Expiry        *uint64 `json:"retryWindowExpiresAtMs"`
		} `json:"grant"`
	}
	if json.Unmarshal(raw, &value) != nil || json.Unmarshal(raw, &required) != nil || required.Grant.Epoch == nil || required.Grant.RetryWindowID == nil || required.Grant.Expiry == nil {
		_ = c.Close()
		return value.Grant, errors.New("invalid runtime control grant")
	}
	if _, err := wireuuid.Normalize(value.Grant.RetryWindowID); err != nil {
		_ = c.Close()
		return ControlGrant{}, errors.New("invalid runtime control grant")
	}
	return value.Grant, nil
}

// SetCompatibilityFence controls the host's live-controller fence. The
// caller must negotiate the capability when acquiring control and retain the
// fence until all guarded work is reconciled. Older host binaries may ignore
// its journal field, so this operation alone does not establish rollback safety.
func (c *Client) SetCompatibilityFence(ctx context.Context, epoch uint64, armed bool, owner string, revision uint64) error {
	if c == nil || epoch == 0 || !c.SupportsCapability(AgentSteerFenceCapability) {
		return errors.New("runtime compatibility fence is unavailable")
	}
	id, err := wireuuid.Normalize(owner)
	if err != nil || id != owner || id == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid runtime compatibility fence owner")
	}
	_, err = c.call(ctx, map[string]any{"op": "setCompatibilityFence", "epoch": epoch, "armed": armed, "owner": owner, "revision": revision}, "ok")
	return err
}

// AdvanceCompatibilityFence reserves one host revision. A lost response is
// uncertain; callers must not retry it or commit the guarded intent.
func (c *Client) AdvanceCompatibilityFence(ctx context.Context, epoch uint64, owner string, expected uint64) (uint64, error) {
	if c == nil || epoch == 0 || expected == math.MaxUint64 || !c.SupportsCapability(AgentSteerFenceCapability) {
		return 0, errors.New("runtime compatibility fence is unavailable")
	}
	id, err := wireuuid.Normalize(owner)
	if err != nil || id != owner || id == "00000000-0000-0000-0000-000000000000" {
		return 0, errors.New("invalid runtime compatibility fence owner")
	}
	raw, err := c.call(ctx, map[string]any{"op": "advanceCompatibilityFence", "epoch": epoch, "owner": owner, "expectedRevision": expected}, "compatibilityFence")
	if err != nil {
		return 0, err
	}
	var response struct {
		Revision *uint64 `json:"revision"`
	}
	if json.Unmarshal(raw, &response) != nil || response.Revision == nil || *response.Revision != expected+1 {
		_ = c.Close()
		return 0, errors.New("invalid runtime compatibility fence revision")
	}
	return *response.Revision, nil
}

// Reconcile returns the host's inventory as JSON until its complete typed
// schema and daemon-side ownership rules are ported.
func (c *Client) Reconcile(ctx context.Context, epoch uint64) (json.RawMessage, error) {
	raw, err := c.call(ctx, map[string]any{"op": "reconcile", "epoch": epoch}, "inventory")
	if err != nil {
		return nil, err
	}
	var value struct {
		Inventory json.RawMessage `json:"inventory"`
	}
	if json.Unmarshal(raw, &value) != nil || len(value.Inventory) == 0 || string(value.Inventory) == "null" {
		_ = c.Close()
		return nil, errors.New("invalid runtime inventory")
	}
	return value.Inventory, nil
}
func (c *Client) Close() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		return nil
	}
	c.closed = true
	if c.owner != nil {
		return nil
	}
	return c.conn.Close()
}
