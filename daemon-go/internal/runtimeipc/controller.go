package runtimeipc

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"path/filepath"
	"reflect"
	"slices"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ControllerRegistry owns one lease per runtime root for a daemon incarnation.
// It must be shared by every task attached to that daemon. Creating another
// registry and acquiring the same root fences the previous controller.
type ControllerRegistry struct {
	mu      sync.Mutex
	entries map[string]*controllerEntry
}
type controllerEntry struct {
	owner     *SharedController
	uncertain bool
}

var ErrCommandBusy = errors.New("runtime command channel is busy")

// SharedController owns one host-issued epoch and retry window. It opens a
// separate stream for each command so long-poll readers cannot block commands.
// It does not create provider sessions or enforce task-level lifecycle policy.
type SharedController struct {
	mu                                    sync.Mutex
	commandMu                             sync.Mutex
	serviceMu                             sync.Mutex
	deferredMu                            sync.Mutex
	deferredIngress                       map[string]struct{}
	eventMu                               sync.Mutex
	root, credential, namespace, instance string
	hello                                 ClientHello
	hostCapabilities                      []string
	grant                                 ControlGrant
	stopped                               bool
	compatibilityFenceClear               bool // guarded by mu; false also means unknown
	taskStreams                           chan struct{}
	eventHub                              *eventWaitHub
}

// Get acquires control on first use, then returns the same controller for the
// same private root. An ambiguous acquisition poisons this registry entry;
// creating another epoch requires a new daemon incarnation and reconciliation.
func (r *ControllerRegistry) Get(ctx context.Context, root, credential string, hello ClientHello) (*SharedController, error) {
	if credential == "" {
		return nil, errors.New("runtime controller credential is empty")
	}
	endpoint, err := ReadEndpoint(root)
	if err != nil {
		return nil, err
	}
	canonical, err := filepath.EvalSymlinks(root)
	if err != nil {
		return nil, err
	}
	canonical, err = filepath.Abs(canonical)
	if err != nil {
		return nil, err
	}
	if hello.Capabilities == nil {
		hello.Capabilities = []string{}
	}
	hello.Capabilities = append([]string{}, hello.Capabilities...)
	if hello.Build != nil {
		build := *hello.Build
		hello.Build = &build
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.entries == nil {
		r.entries = make(map[string]*controllerEntry)
	}
	if entry := r.entries[canonical]; entry != nil {
		if entry.uncertain {
			return nil, errors.New("runtime control acquisition requires reconciliation")
		}
		owner := entry.owner
		if owner == nil || owner.instance != endpoint.Instance || owner.namespace != endpoint.Namespace || subtle.ConstantTimeCompare([]byte(owner.credential), []byte(credential)) != 1 || !reflect.DeepEqual(owner.hello, hello) {
			return nil, errors.New("runtime controller identity or capabilities changed")
		}
		owner.mu.Lock()
		stopped := owner.stopped
		owner.mu.Unlock()
		if stopped {
			return nil, errors.New("runtime controller is stopped")
		}
		return owner, nil
	}
	client, hostHello, err := DialController(ctx, canonical, credential, hello)
	if err != nil {
		return nil, err
	}
	defer client.Close()
	grant, err := client.AcquireControl(ctx, hello)
	if err != nil {
		var decision *HostError
		if !errors.As(err, &decision) {
			r.entries[canonical] = &controllerEntry{uncertain: true}
		}
		return nil, err
	}
	owner := &SharedController{root: canonical, credential: credential, namespace: hostHello.Namespace, instance: hostHello.RuntimeInstance, hello: hello, hostCapabilities: append([]string(nil), hostHello.Capabilities...), grant: grant}
	r.entries[canonical] = &controllerEntry{owner: owner}
	return owner, nil
}

// Identity and Grant are immutable for the life of this owner.
func (c *SharedController) Identity() (string, string) { return c.namespace, c.instance }
func (c *SharedController) Grant() ControlGrant        { return c.grant }

// AgentSteering requires an explicit opt-in on the controller and support
// on the service stream that is about to handle or recover the request.
func (c *SharedController) AgentSteering(service *Client) bool {
	return c.RequiresCapability(AgentSteerFenceCapability) && c.RequiresCapability(AgentSteerCapability) && service != nil && service.SupportsCapability(AgentSteerCapability)
}

// RequiresCapability reports what this controller requested at acquisition.
// A host advertising a capability does not mean the controller negotiated it.
func (c *SharedController) RequiresCapability(capability string) bool {
	return c != nil && slices.Contains(c.hello.Capabilities, capability)
}

// CompatibilityFenceMayBeArmed is a conservative local hint. A new
// controller starts unknown, so recovery checks the host at least once.
func (c *SharedController) CompatibilityFenceMayBeArmed() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return !c.compatibilityFenceClear
}

// SetCompatibilityFenceUnderControl requires the caller to hold the
// ingress gate. Mark an attempted arm as unknown before contacting the host:
// a lost reply may still have durably armed it.
func (c *SharedController) SetCompatibilityFenceUnderControl(ctx context.Context, armed bool, owner string, revision uint64) error {
	if !c.RequiresCapability(AgentSteerFenceCapability) {
		return errors.New("runtime controller did not negotiate the compatibility fence")
	}
	if armed {
		c.mu.Lock()
		c.compatibilityFenceClear = false
		c.mu.Unlock()
	}
	stream, err := c.OpenStream(ctx)
	if err != nil {
		return err
	}
	defer stream.Close()
	if err = stream.SetCompatibilityFence(ctx, c.grant.Epoch, armed, owner, revision); err != nil {
		return err
	}
	return nil
}

// AdvanceCompatibilityFenceUnderControl is a single host call. A caller
// holding the ingress gate and SQLite writer reservation must commit the
// returned revision atomically with its guarded intent.
func (c *SharedController) AdvanceCompatibilityFenceUnderControl(ctx context.Context, owner string, expected uint64) (uint64, error) {
	if !c.RequiresCapability(AgentSteerFenceCapability) {
		return 0, errors.New("runtime controller did not negotiate the compatibility fence")
	}
	c.mu.Lock()
	c.compatibilityFenceClear = false
	c.mu.Unlock()
	stream, err := c.OpenStream(ctx)
	if err != nil {
		return 0, err
	}
	defer stream.Close()
	return stream.AdvanceCompatibilityFence(ctx, c.grant.Epoch, owner, expected)
}

// MarkCompatibilityFenceClearUnderControl follows the caller's durable
// release bookkeeping; the ingress gate must still be held.
func (c *SharedController) MarkCompatibilityFenceClearUnderControl() {
	c.mu.Lock()
	c.compatibilityFenceClear = true
	c.mu.Unlock()
}

// OpenStream authenticates a separate read/poll stream without acquiring
// control again. The caller owns the returned stream and must close it.
func (c *SharedController) OpenStream(ctx context.Context) (*Client, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.stopped {
		return nil, errors.New("runtime controller is stopped")
	}
	return c.open(ctx)
}

// TaskStream is a task-owned handle, not a permanently occupied host socket.
// Calls lease a bounded connection; closing or fencing one handle does not
// affect other tasks that share this controller epoch.
func (c *SharedController) TaskStream() *Client {
	return &Client{owner: c}
}

func (c *SharedController) leaseTaskStream(ctx context.Context) (*Client, func(), error) {
	c.mu.Lock()
	if c.stopped {
		c.mu.Unlock()
		return nil, nil, errors.New("runtime controller is stopped")
	}
	if c.taskStreams == nil {
		// Reserve ordinary host capacity for admission, command recovery,
		// ingress supervision, and event readiness.
		c.taskStreams = make(chan struct{}, 3)
	}
	leases := c.taskStreams
	c.mu.Unlock()
	select {
	case leases <- struct{}{}:
	case <-ctx.Done():
		return nil, nil, ctx.Err()
	}
	stream, err := c.OpenStream(ctx)
	if err != nil {
		<-leases
		return nil, nil, err
	}
	return stream, func() { _ = stream.Close(); <-leases }, nil
}

// OpenServiceStream opens an epoch-bound ingress service connection without
// acquiring a new controller epoch. The caller must close the stream.
func (c *SharedController) OpenServiceStream(ctx context.Context) (*Client, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.stopped {
		return nil, errors.New("runtime controller is stopped")
	}
	client, hello, err := DialService(ctx, c.root, c.credential, c.grant.Epoch, c.hello)
	if err != nil {
		return nil, err
	}
	instance, err := wireuuid.Normalize(hello.RuntimeInstance)
	if err != nil || instance != c.instance || hello.Namespace != c.namespace {
		_ = client.Close()
		return nil, errors.New("runtime controller host changed")
	}
	return client, nil
}

// WithIngressControl serializes forwarded effects across all service streams
// for this owner and confirms its epoch immediately before invoking work.
// Work must route to a live session and retain its own durable receipt.
func (c *SharedController) WithIngressControl(ctx context.Context, work func() error) error {
	if work == nil {
		return errors.New("runtime ingress work is missing")
	}
	return c.WithIngressInventory(ctx, func(json.RawMessage) error { return work() })
}

// WithIngressInventory holds the service gate while inspecting the current
// epoch's inventory and applying a receipt-backed reconciliation.
func (c *SharedController) WithIngressInventory(ctx context.Context, work func(json.RawMessage) error) error {
	c.serviceMu.Lock()
	defer c.serviceMu.Unlock()
	if work == nil {
		return errors.New("runtime ingress work is missing")
	}
	stream, err := c.OpenStream(ctx)
	if err != nil {
		return err
	}
	inventory, err := stream.Reconcile(ctx, c.grant.Epoch)
	_ = stream.Close()
	if err != nil {
		return err
	}
	return work(inventory)
}

// TryTrackDeferredIngress prevents another service stream from replaying the
// uncertain reservation while its original effect is still in flight. The
// bounded registry is shared by every service attached to this controller.
func (c *SharedController) TryTrackDeferredIngress(requestID string) bool {
	c.deferredMu.Lock()
	defer c.deferredMu.Unlock()
	if c.deferredIngress == nil {
		c.deferredIngress = make(map[string]struct{})
	}
	if _, exists := c.deferredIngress[requestID]; exists || len(c.deferredIngress) >= 64 {
		return false
	}
	c.deferredIngress[requestID] = struct{}{}
	return true
}

func (c *SharedController) DeferredIngressActive(requestID string) bool {
	c.deferredMu.Lock()
	defer c.deferredMu.Unlock()
	_, exists := c.deferredIngress[requestID]
	return exists
}

func (c *SharedController) FinishDeferredIngress(requestID string) {
	c.deferredMu.Lock()
	delete(c.deferredIngress, requestID)
	c.deferredMu.Unlock()
}

func (c *SharedController) open(ctx context.Context) (*Client, error) {
	client, hello, err := DialController(ctx, c.root, c.credential, c.hello)
	if err != nil {
		return nil, err
	}
	instance, err := wireuuid.Normalize(hello.RuntimeInstance)
	if err != nil || instance != c.instance || hello.Namespace != c.namespace {
		_ = client.Close()
		return nil, errors.New("runtime controller host changed")
	}
	return client, nil
}

// Execute serializes mutations across attachments and retains the caller's
// exact command ID. The caller must coordinate task ownership and durable
// intent before sending and reconcile unknown outcomes before another action.
func (c *SharedController) Execute(ctx context.Context, commandID string, session *SessionRef, action json.RawMessage) (CommandReceipt, error) {
	if isSteerAction(action) {
		return CommandReceipt{}, errors.New("steer requires single-attempt execution")
	}
	return c.execute(ctx, commandID, session, action, true)
}

// ExecuteOnce sends at most one envelope and does not reconnect or resend on
// a lost response. A caller that durably recorded the attempt must query the
// original command and retain uncertainty if no receipt is available.
func (c *SharedController) ExecuteOnce(ctx context.Context, commandID string, session *SessionRef, action json.RawMessage) (CommandReceipt, error) {
	return c.execute(ctx, commandID, session, action, false)
}

// WithTrySingleCommand reserves the command channel and an authenticated
// stream before work commits a one-way attempt. It never waits for another
// command and the supplied sender can be used at most once. Work must invoke
// the sender synchronously and must not retain it after returning.
func (c *SharedController) WithTrySingleCommand(ctx context.Context, work func(func(string, *SessionRef, json.RawMessage) (CommandReceipt, error)) error) error {
	if ctx == nil || work == nil {
		return errors.New("runtime command reservation is unavailable")
	}
	if !c.commandMu.TryLock() {
		return ErrCommandBusy
	}
	defer c.commandMu.Unlock()
	c.mu.Lock()
	if c.stopped {
		c.mu.Unlock()
		return errors.New("runtime controller is stopped")
	}
	client, err := c.open(ctx)
	c.mu.Unlock()
	if err != nil {
		return err
	}
	defer client.Close()
	used := false
	send := func(commandID string, session *SessionRef, action json.RawMessage) (CommandReceipt, error) {
		if used {
			return CommandReceipt{}, errors.New("runtime command reservation was already used")
		}
		used = true
		command, err := wireuuid.Normalize(commandID)
		if err != nil || !json.Valid(action) {
			return CommandReceipt{}, errors.New("invalid runtime command")
		}
		envelope := ActionEnvelope{Namespace: c.namespace, RuntimeInstance: c.instance, Epoch: c.grant.Epoch, RetryWindowID: c.grant.RetryWindowID, CommandID: command, Session: session, Action: action}
		receipt, err := executeOnce(ctx, client, envelope)
		var host *HostError
		if errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unknownWindow" || host.Code == "expiredWindow") {
			c.mu.Lock()
			c.stopped = true
			c.mu.Unlock()
		}
		return receipt, err
	}
	return work(send)
}

func (c *SharedController) execute(ctx context.Context, commandID string, session *SessionRef, action json.RawMessage, retry bool) (CommandReceipt, error) {
	c.commandMu.Lock()
	defer c.commandMu.Unlock()
	c.mu.Lock()
	if c.stopped {
		c.mu.Unlock()
		return CommandReceipt{}, errors.New("runtime controller is stopped")
	}
	command, err := wireuuid.Normalize(commandID)
	if err != nil {
		c.mu.Unlock()
		return CommandReceipt{}, err
	}
	if !json.Valid(action) {
		c.mu.Unlock()
		return CommandReceipt{}, errors.New("invalid runtime command action")
	}
	client, err := c.open(ctx)
	c.mu.Unlock()
	if err != nil {
		return CommandReceipt{}, err
	}
	defer client.Close()
	envelope := ActionEnvelope{Namespace: c.namespace, RuntimeInstance: c.instance, Epoch: c.grant.Epoch, RetryWindowID: c.grant.RetryWindowID, CommandID: command, Session: session, Action: action}
	var receipt CommandReceipt
	if retry {
		receipt, err = ExecuteWithRecovery(ctx, client, func(ctx context.Context) (CommandConnection, Hello, error) {
			fresh, hello, err := DialController(ctx, c.root, c.credential, c.hello)
			return fresh, hello, err
		}, envelope)
	} else {
		receipt, err = executeOnce(ctx, client, envelope)
	}
	var host *HostError
	if errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unknownWindow" || host.Code == "expiredWindow") {
		c.mu.Lock()
		c.stopped = true
		c.mu.Unlock()
	}
	return receipt, err
}

// Stop releases local authority only; it does not stop the host or sessions.
func (c *SharedController) Stop() {
	c.commandMu.Lock()
	defer c.commandMu.Unlock()
	c.mu.Lock()
	defer c.mu.Unlock()
	c.stopped = true
}
