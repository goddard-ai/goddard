package runtimeipc

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"path/filepath"
	"reflect"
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

// SharedController owns one host-issued epoch and retry window. It opens a
// separate stream for each command so long-poll readers cannot block commands.
// It does not create provider sessions or enforce task-level lifecycle policy.
type SharedController struct {
	mu                                    sync.Mutex
	commandMu                             sync.Mutex
	serviceMu                             sync.Mutex
	eventMu                               sync.Mutex
	root, credential, namespace, instance string
	hello                                 ClientHello
	grant                                 ControlGrant
	stopped                               bool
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
	owner := &SharedController{root: canonical, credential: credential, namespace: hostHello.Namespace, instance: hostHello.RuntimeInstance, hello: hello, grant: grant}
	r.entries[canonical] = &controllerEntry{owner: owner}
	return owner, nil
}

// Identity and Grant are immutable for the life of this owner.
func (c *SharedController) Identity() (string, string) { return c.namespace, c.instance }
func (c *SharedController) Grant() ControlGrant        { return c.grant }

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
	c.serviceMu.Lock()
	defer c.serviceMu.Unlock()
	if work == nil {
		return errors.New("runtime ingress work is missing")
	}
	stream, err := c.OpenStream(ctx)
	if err != nil {
		return err
	}
	_, err = stream.Reconcile(ctx, c.grant.Epoch)
	_ = stream.Close()
	if err != nil {
		return err
	}
	return work()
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
	receipt, err := ExecuteWithRecovery(ctx, client, func(ctx context.Context) (CommandConnection, Hello, error) {
		fresh, hello, err := DialController(ctx, c.root, c.credential, c.hello)
		return fresh, hello, err
	}, envelope)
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
