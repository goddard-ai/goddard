package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"net"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableIngressRoute resolves one currently attached session generation. The
// resolver must retain the selected attachment until release is called and
// confirm its owner and generation before returning it. As in the Rust host,
// an effect already selected can finish while the attachment is retiring.
// Unknown, busy, or not-yet-attached sessions return nil and are left for a
// later drain. The final argument requests owner lookup for receipt replay;
// the returned execute must never be called in that mode. For new work execute
// must enforce agent command scope and return a host outcome.
type StableIngressRoute func(context.Context, runtimeipc.ForwardedRequest, bool) (taskID string, session runtimeipc.SessionRef, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, release func())

type stableIngressWorker struct {
	cancel  context.CancelFunc
	session runtimeipc.SessionRef
	execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage
}

// One host drain routes all of that controller's attached sessions. Each
// attachment retains its own lifetime and executor; the service ends only
// after the last attachment leaves or the service itself fails.
type sharedIngressService struct {
	cancel  context.CancelFunc
	done    chan struct{}
	err     error // written once before done closes
	members int   // protected by the manager lock
}

var errIngressResourceDeferred = errors.New("resource ingress is temporarily unavailable")

// Both helpers require the manager lock and the attachment lock.
func (m *StableRuntimeManager) indexIngressLocked(a *ManagedStableAttachment) {
	if m.ingressRoutes == nil {
		m.ingressRoutes = make(map[runtimeipc.SessionRef]map[*ManagedStableAttachment]struct{})
	}
	ref := a.ingress.session
	if m.ingressRoutes[ref] == nil {
		m.ingressRoutes[ref] = make(map[*ManagedStableAttachment]struct{})
	}
	m.ingressRoutes[ref][a] = struct{}{}
}

func (m *StableRuntimeManager) unindexIngressLocked(a *ManagedStableAttachment) {
	if a.ingress == nil {
		return
	}
	ref := a.ingress.session
	delete(m.ingressRoutes[ref], a)
	if len(m.ingressRoutes[ref]) == 0 {
		delete(m.ingressRoutes, ref)
	}
}

// StartIngressService supervises agent traffic for this attachment. The
// caller must consume the returned result and reconcile unexpected failures.
// Close cancels the worker without stopping the surviving runtime host.
func (a *ManagedStableAttachment) StartIngressService(ctx context.Context, runtimeID string, execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage) (<-chan error, error) {
	if ctx == nil || execute == nil {
		return nil, errors.New("runtime ingress service is not initialized")
	}
	runtimeID, err := wireuuid.Normalize(runtimeID)
	if err != nil || runtimeID == "00000000-0000-0000-0000-000000000000" {
		return nil, errors.New("invalid daemon runtime identity")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.manager.live == nil || a.manager.live.db == nil || a.attachment == nil {
		return nil, errors.New("stable runtime attachment is closed")
	}
	if a.ingress != nil {
		return nil, errors.New("runtime ingress service is already running")
	}
	controller, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || controller == nil {
		return nil, errors.New("stable runtime controller is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return nil, errors.New("stable runtime attachment was replaced")
	}
	a.attachment.mu.Lock()
	stopped := a.attachment.stopped || a.attachment.gate.terminated
	row := a.attachment.row
	a.attachment.mu.Unlock()
	if stopped {
		return nil, errors.New("stable runtime attachment is stopped")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	life, cancel := context.WithCancel(ctx)
	worker := &stableIngressWorker{cancel: cancel, session: runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}}
	worker.execute = func(ctx context.Context, task, runtime string, request runtimeipc.ForwardedRequest) json.RawMessage {
		workCtx, stop := context.WithCancel(ctx)
		defer stop()
		unregister := context.AfterFunc(life, stop)
		defer unregister()
		if life.Err() != nil {
			stop()
		}
		return execute(workCtx, task, runtime, request)
	}
	m := a.manager
	m.mu.Lock()
	if m.attachments[a.taskID] != a {
		m.mu.Unlock()
		cancel()
		return nil, errors.New("stable runtime attachment was replaced")
	}
	if m.ingressServices == nil {
		m.ingressServices = make(map[*runtimeipc.SharedController]*sharedIngressService)
	}
	service := m.ingressServices[controller]
	start := false
	var serviceCtx context.Context
	if service != nil {
		select {
		case <-service.done:
			m.mu.Unlock()
			cancel()
			return nil, errors.New("runtime ingress service requires reconciliation")
		default:
		}
	} else {
		var stop context.CancelFunc
		serviceCtx, stop = context.WithCancel(context.Background())
		service = &sharedIngressService{cancel: stop, done: make(chan struct{})}
		m.ingressServices[controller] = service
		start = true
	}
	service.members++
	a.ingress = worker
	a.ingressRuntime = runtimeID
	m.indexIngressLocked(a)
	m.mu.Unlock()
	a.freshAdmission = false
	if start {
		go func() {
			service.err = RunStableIngressService(serviceCtx, controller, m.live.db, m.IngressRoute(controller, execute))
			close(service.done)
		}()
	}
	result := make(chan error, 1)
	go func() {
		var err error
		select {
		case <-life.Done():
			err = life.Err()
		case <-service.done:
			err = service.err
		}
		if life.Err() != nil {
			err = life.Err()
		}
		cancel()
		a.mu.Lock()
		m.mu.Lock()
		if a.ingress == worker {
			m.unindexIngressLocked(a)
			a.ingress = nil
			a.ingressRuntime = ""
		}
		service.members--
		if service.members == 0 {
			if m.ingressServices[controller] == service {
				delete(m.ingressServices, controller)
			}
			service.cancel()
		}
		m.mu.Unlock()
		a.mu.Unlock()
		result <- err
		close(result)
	}()
	return result, nil
}

// IngressRoute resolves requests only to a current, live attachment owned by
// the given controller. The executor receives the task and runtime identities
// from that attachment, never from the request subject. It must enforce agent
// scope and return a ForwardedOutcome. Keeping a pointer to the attachment
// mirrors Rust's retained link: detachment prevents later routing but does not
// invalidate an effect already selected for execution.
func (m *StableRuntimeManager) IngressRoute(controller *runtimeipc.SharedController, execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage) StableIngressRoute {
	return func(ctx context.Context, request runtimeipc.ForwardedRequest, replay bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		if m == nil || controller == nil || execute == nil {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		m.mu.Lock()
		candidates := make([]*ManagedStableAttachment, 0, len(m.ingressRoutes[request.Session]))
		for attachment := range m.ingressRoutes[request.Session] {
			candidates = append(candidates, attachment)
		}
		m.mu.Unlock()
		var selected *ManagedStableAttachment
		var selectedRef runtimeipc.SessionRef
		var selectedRuntime string
		var selectedExecute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage
		var resourceAcquire bool
		var subject struct {
			Type      string `json:"type"`
			Operation struct {
				Action string `json:"action"`
			} `json:"operation"`
		}
		subjectErr := json.Unmarshal(request.Subject, &subject)
		for _, candidate := range candidates {
			if !candidate.mu.TryLock() {
				return "", runtimeipc.SessionRef{}, nil, nil
			}
			if candidate.closed || candidate.manager != m || candidate.attachment == nil || candidate.owner != controller {
				candidate.mu.Unlock()
				continue
			}
			m.mu.Lock()
			current := m.attachments[candidate.taskID] == candidate
			m.mu.Unlock()
			if !candidate.attachment.mu.TryLock() {
				candidate.mu.Unlock()
				return "", runtimeipc.SessionRef{}, nil, nil
			}
			row := candidate.attachment.row
			live := !candidate.attachment.stopped && !candidate.attachment.gate.terminated && row.Status == "live"
			activeTurn := candidate.attachment.gate.active
			candidate.attachment.mu.Unlock()
			if !replay && subjectErr == nil && subject.Type == "agentResources" && subject.Operation.Action == "acquire" && candidate.resourceOwner != nil && activeTurn != "" && candidate.resourceObservedTurn != activeTurn {
				candidate.mu.Unlock()
				return "", runtimeipc.SessionRef{}, nil, nil
			}
			runtime := candidate.ingressRuntime
			selectedCallback := execute
			if candidate.ingress != nil && candidate.ingress.execute != nil {
				selectedCallback = candidate.ingress.execute
			}
			managedResource := candidate.resourceOwner != nil
			candidate.mu.Unlock()
			ref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
			if current && live && runtime != "" && ref == request.Session {
				if selected != nil {
					return "", runtimeipc.SessionRef{}, nil, nil
				}
				selected, selectedRef, selectedRuntime = candidate, ref, runtime
				selectedExecute = selectedCallback
				resourceAcquire = managedResource && subjectErr == nil && subject.Type == "agentResources" && subject.Operation.Action == "acquire"
			}
		}
		if selected == nil {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		task := selected.taskID
		run := func(ctx context.Context, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
			return selectedExecute(ctx, task, selectedRuntime, forwarded)
		}
		if resourceAcquire && !replay {
			wrapped, release, err := m.holdIngressResource(ctx, controller, task, selectedRuntime, request.RequestID, selectedRef, run)
			if errors.Is(err, errIngressResourceDeferred) || errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded) {
				return "", runtimeipc.SessionRef{}, nil, nil
			}
			if err != nil {
				return task, selectedRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
					return ingressOutcome("failed", "resource preflight requires reconciliation")
				}, func() { _ = selected }
			}
			return task, selectedRef, wrapped, release
		}
		return task, selectedRef, run, func() { _ = selected }
	}
}

// ServiceStableIngress drains one page over a dedicated service connection.
// All effects are serialized under the shared controller's ingress gate and
// preceded by a fresh epoch check. Reporting failures leave the durable receipt
// in place; callers reconnect and drain again without repeating the effect.
func ServiceStableIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, now uint64, waitMS uint64) error {
	if controller == nil || service == nil || db == nil || route == nil {
		return errors.New("runtime ingress service is not initialized")
	}
	epoch := controller.Grant().Epoch
	requests, err := service.ServiceDrain(ctx, epoch, waitMS)
	if err != nil {
		return err
	}
	for _, request := range requests {
		err = controller.WithIngressControl(ctx, func() error {
			task, session, execute, release := route(ctx, request, true)
			if execute == nil || release == nil {
				if release != nil {
					release()
				}
				return nil
			}
			outcome, found, readErr := readStableIngressReceipt(ctx, db, task, session, request, now)
			release()
			if readErr != nil {
				outcome, found = ingressOutcome("uncertain", "the receipts store could not be read"), true
			}
			if found {
				_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
				return err
			}
			task, session, execute, release = route(ctx, request, false)
			if release != nil {
				defer release()
			}
			if execute == nil || release == nil {
				return nil
			}
			outcome = ServeStableIngress(ctx, db, task, session, request, now, execute)
			_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
			return err
		})
		if err != nil {
			return err
		}
	}
	return nil
}

// RunStableIngressService runs until cancelled or a non-transport failure
// requires supervision. It reconnects torn service streams without acquiring
// another epoch or repeating an effect. The caller owns its lifetime and must
// provide a route resolver before starting it.
func RunStableIngressService(ctx context.Context, controller *runtimeipc.SharedController, db *sql.DB, route StableIngressRoute) error {
	if controller == nil || db == nil || route == nil {
		return errors.New("runtime ingress service is not initialized")
	}
	var service *runtimeipc.Client
	defer func() {
		if service != nil {
			_ = service.Close()
		}
	}()
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		var err error
		if service == nil {
			service, err = controller.OpenServiceStream(ctx)
		}
		if err == nil {
			err = ServiceStableIngress(ctx, controller, service, db, route, uint64(time.Now().Unix()), 200)
		}
		if err != nil {
			if ctx.Err() != nil {
				return ctx.Err()
			}
			var network net.Error
			if !errors.As(err, &network) && !errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
				return err
			}
			if service != nil {
				_ = service.Close()
				service = nil
			}
		}
		// A forwarded request with no attached owner remains immediately
		// readable, so bound polling even when the host returns without wait.
		timer := time.NewTimer(100 * time.Millisecond)
		select {
		case <-ctx.Done():
			timer.Stop()
			return ctx.Err()
		case <-timer.C:
		}
	}
}
