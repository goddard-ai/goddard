package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"math"
	"net"
	"strconv"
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

type certifiedIngressRoute func(context.Context, runtimeipc.ForwardedRequest, bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool)

type agentPromptIngressHandler func(context.Context, *runtimeipc.Client, string, runtimeipc.ForwardedRequest) error
type agentSteerReportRecovery func(context.Context, *runtimeipc.Client) error

func (r certifiedIngressRoute) legacy() StableIngressRoute {
	return func(ctx context.Context, req runtimeipc.ForwardedRequest, replay bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		task, session, execute, release, _ := r(ctx, req, replay)
		return task, session, execute, release
	}
}
func uncertifiedRoute(r StableIngressRoute) certifiedIngressRoute {
	return func(ctx context.Context, req runtimeipc.ForwardedRequest, replay bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
		task, session, execute, release := r(ctx, req, replay)
		return task, session, execute, release, false
	}
}

type stableIngressWorker struct {
	cancel      context.CancelFunc
	life        context.Context
	session     runtimeipc.SessionRef
	execute     func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage
	certifyRead bool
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
// Close cancels the worker without stopping the surviving runtime host. An
// optional true certifies that this executor's agentReadSession handling has
// no durable or external effects; callers must verify the actual handler.
func (a *ManagedStableAttachment) StartIngressService(ctx context.Context, runtimeID string, execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage, certifyRead ...bool) (<-chan error, error) {
	if ctx == nil || execute == nil || len(certifyRead) > 1 {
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
	worker := &stableIngressWorker{cancel: cancel, life: life, session: runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}, certifyRead: len(certifyRead) == 1 && certifyRead[0]}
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
	promptConfig := m.agentPromptIngress
	a.ingress = worker
	a.ingressRuntime = runtimeID
	m.indexIngressLocked(a)
	m.mu.Unlock()
	a.freshAdmission = false
	if start {
		go func() {
			var promptHandler agentPromptIngressHandler
			var steerRecovery agentSteerReportRecovery
			if promptConfig != nil {
				promptHandler = func(ctx context.Context, stream *runtimeipc.Client, source string, request runtimeipc.ForwardedRequest) error {
					return m.handleAgentPromptIngress(ctx, promptConfig, controller, stream, source, request)
				}
				if promptConfig.PublishSteer != nil {
					var cursor string
					var nextFenceCheck time.Time
					steerRecovery = func(ctx context.Context, stream *runtimeipc.Client) error {
						// The scanner can settle attempted commands, so it needs the
						// same host contract as the public steer handler.
						if !controller.AgentSteering(stream) || !controller.CompatibilityFenceMayBeArmed() || time.Now().Before(nextFenceCheck) {
							return nil
						}
						nextFenceCheck = time.Now().Add(time.Second)
						if err := m.recoverSettledAgentSteerReports(ctx, controller, stream, promptConfig.PublishSteer, promptConfig.ReleaseSteer, &cursor, true); err != nil {
							return err
						}
						// An untouched host has no local fence owner. Avoid a
						// SQLite writer reservation on every idle poll.
						var exists bool
						if err := m.live.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_compatibility')`).Scan(&exists); err != nil || !exists {
							return err
						}
						err := controller.WithIngressControl(ctx, func() error {
							return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, controller)
						})
						if err != nil {
							var network net.Error
							var host *runtimeipc.HostError
							if ctx.Err() != nil || errors.As(err, &network) || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || (errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unauthorized")) {
								return err
							}
						}
						return nil // Retry local contention or malformed evidence later.
					}
				}
			}
			service.err = runCertifiedIngressService(serviceCtx, controller, m.live.db, m.certifiedIngressRoute(controller, execute), steerRecovery, promptHandler)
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
	return m.certifiedIngressRoute(controller, execute).legacy()
}

func (m *StableRuntimeManager) certifiedIngressRoute(controller *runtimeipc.SharedController, execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage) certifiedIngressRoute {
	return func(ctx context.Context, request runtimeipc.ForwardedRequest, replay bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
		if m == nil || controller == nil || execute == nil {
			return "", runtimeipc.SessionRef{}, nil, nil, false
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
		var resourceAcquire, selectedRead bool
		var subject struct {
			Type      string `json:"type"`
			Operation struct {
				Action string `json:"action"`
			} `json:"operation"`
		}
		subjectErr := json.Unmarshal(request.Subject, &subject)
		for _, candidate := range candidates {
			if !candidate.mu.TryLock() {
				return "", runtimeipc.SessionRef{}, nil, nil, false
			}
			if candidate.closed || candidate.manager != m || candidate.attachment == nil || candidate.owner != controller {
				candidate.mu.Unlock()
				continue
			}
			if candidate.ingress != nil && candidate.ingress.life != nil && candidate.ingress.life.Err() != nil {
				candidate.mu.Unlock()
				continue
			}
			m.mu.Lock()
			current := m.attachments[candidate.taskID] == candidate
			m.mu.Unlock()
			if !candidate.attachment.mu.TryLock() {
				candidate.mu.Unlock()
				return "", runtimeipc.SessionRef{}, nil, nil, false
			}
			row := candidate.attachment.row
			live := !candidate.attachment.stopped && !candidate.attachment.gate.terminated && row.Status == "live"
			activeTurn := candidate.attachment.gate.active
			candidate.attachment.mu.Unlock()
			if !replay && subjectErr == nil && subject.Type == "agentResources" && subject.Operation.Action == "acquire" && candidate.resourceOwner != nil && activeTurn != "" && candidate.resourceObservedTurn != activeTurn {
				candidate.mu.Unlock()
				return "", runtimeipc.SessionRef{}, nil, nil, false
			}
			runtime := candidate.ingressRuntime
			selectedCallback := execute
			if candidate.ingress != nil && candidate.ingress.execute != nil {
				selectedCallback = candidate.ingress.execute
			}
			managedResource := candidate.resourceOwner != nil
			certifiedRead := candidate.ingress != nil && candidate.ingress.certifyRead && subjectErr == nil && request.Class == "cli" && subject.Type == "agentReadSession"
			candidate.mu.Unlock()
			ref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
			if current && live && runtime != "" && ref == request.Session {
				if selected != nil {
					return "", runtimeipc.SessionRef{}, nil, nil, false
				}
				selected, selectedRef, selectedRuntime = candidate, ref, runtime
				selectedExecute = selectedCallback
				selectedRead = certifiedRead
				resourceAcquire = managedResource && subjectErr == nil && subject.Type == "agentResources" && subject.Operation.Action == "acquire"
			}
		}
		if selected == nil {
			return "", runtimeipc.SessionRef{}, nil, nil, false
		}
		task := selected.taskID
		run := func(ctx context.Context, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
			return selectedExecute(ctx, task, selectedRuntime, forwarded)
		}
		if resourceAcquire && !replay {
			wrapped, release, err := m.holdIngressResource(ctx, controller, task, selectedRuntime, request.RequestID, selectedRef, run)
			if errors.Is(err, errIngressResourceDeferred) || errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded) {
				return "", runtimeipc.SessionRef{}, nil, nil, false
			}
			if err != nil {
				return task, selectedRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
					return ingressOutcome("failed", "resource preflight requires reconciliation")
				}, func() { _ = selected }, false
			}
			return task, selectedRef, wrapped, release, false
		}
		return task, selectedRef, run, func() { _ = selected }, selectedRead
	}
}

type deferredIngressResult struct {
	requestID      string
	outcome        json.RawMessage
	suppressReport bool
}

type deferredIngressService struct {
	// The shared controller limits workers to 64, so no completed worker
	// blocks forever if this service is cancelled before reading its result.
	finished       chan deferredIngressResult
	active         map[string]context.CancelFunc
	recoveryCursor int
}

func isDeferredAgentAsk(request runtimeipc.ForwardedRequest) bool {
	var command struct {
		Type string `json:"type"`
	}
	return json.Unmarshal(request.Subject, &command) == nil && command.Type == "agentAsk"
}

// Computer Use can wait on desktop approval. Leave the controller free
// to accept the response and resets. Never take over an uncertain action.
func isDeferredComputerUse(request runtimeipc.ForwardedRequest) bool {
	var command struct{ Type string }
	if json.Unmarshal(request.Subject, &command) != nil {
		return false
	}
	switch command.Type {
	case "agentComputerUse", "agentComputerUseRun", "agentComputerUseReset":
		return true
	}
	return false
}

// Archive waits for a desktop response just like rename. An interrupted
// archive retains its pending receipt and must never be executed again.
func isDeferredAgentArchive(request runtimeipc.ForwardedRequest) bool {
	var cmd struct{ Type string }
	return json.Unmarshal(request.Subject, &cmd) == nil && cmd.Type == "agentProposeArchive"
}

// Starting a child task re-enters the runtime controller. Reserve the
// forwarded request first, then execute outside WithIngressControl.
func isDeferredAgentCreate(request runtimeipc.ForwardedRequest) bool {
	var cmd struct{ Type string }
	return json.Unmarshal(request.Subject, &cmd) == nil && cmd.Type == "agentCreateSession"
}

func isDeferredAgentRename(request runtimeipc.ForwardedRequest) bool {
	var command struct {
		Type string `json:"type"`
	}
	return json.Unmarshal(request.Subject, &command) == nil && command.Type == "agentRenameSelf"
}

func (d *deferredIngressService) reportFinished(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, epoch uint64) error {
	for {
		select {
		case result := <-d.finished:
			if cancel := d.active[result.requestID]; cancel != nil {
				cancel()
				delete(d.active, result.requestID)
			}
			if result.suppressReport {
				continue
			}
			if err := controller.WithIngressControl(ctx, func() error {
				_, err := service.ServiceResult(ctx, epoch, result.requestID, result.outcome)
				return err
			}); err != nil {
				return err // The durable receipt will be replayed on reconnect.
			}
		default:
			return nil
		}
	}
}

// A successful host drain is a complete current inventory of unresolved
// forwarded requests. Host-side settlement or cancellation can remove a
// request before its own deadline; stop its local waiter as well.
func (d *deferredIngressService) cancelWithdrawn(requests []runtimeipc.ForwardedRequest) {
	if len(d.active) == 0 {
		return
	}
	present := make(map[string]struct{}, len(requests))
	for _, request := range requests {
		present[request.RequestID] = struct{}{}
	}
	for requestID, cancel := range d.active {
		if _, ok := present[requestID]; !ok {
			cancel()
		}
	}
}

func (d *deferredIngressService) cancelAll() {
	for _, cancel := range d.active {
		cancel()
	}
}

// ServiceStableIngress drains one page over a dedicated service connection.
// All effects are serialized under the shared controller's ingress gate and
// preceded by a fresh epoch check. Reporting failures leave the durable receipt
// in place; callers reconnect and drain again without repeating the effect.
func ServiceStableIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, now uint64, waitMS uint64) error {
	return serviceStableIngress(ctx, controller, service, db, route, now, waitMS, nil)
}

func serviceStableIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, now uint64, waitMS uint64, deferred *deferredIngressService) error {
	return serviceCertifiedIngress(ctx, controller, service, db, uncertifiedRoute(route), now, waitMS, deferred)
}

func serviceCertifiedIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route certifiedIngressRoute, now uint64, waitMS uint64, deferred *deferredIngressService, promptHandlers ...agentPromptIngressHandler) error {
	if controller == nil || service == nil || db == nil || route == nil || len(promptHandlers) > 1 {
		return errors.New("runtime ingress service is not initialized")
	}
	epoch := controller.Grant().Epoch
	namespace, instance := controller.Identity()
	if deferred != nil {
		if err := deferred.reportFinished(ctx, controller, service, epoch); err != nil {
			return err
		}
		if err := recoverCompletedAgentAsks(ctx, controller, service, db, route.legacy(), &deferred.recoveryCursor); err != nil {
			return err
		}
	}
	requests, err := service.ServiceDrain(ctx, epoch, waitMS)
	if err != nil {
		return err
	}
	if deferred != nil {
		deferred.cancelWithdrawn(requests)
	}
	for _, request := range requests {
		err = controller.WithIngressControl(ctx, func() error {
			// Another service stream may see the same host-redelivered record
			// while a worker owns its pending receipt. Do not report uncertainty.
			if controller.DeferredIngressActive(request.RequestID) {
				return nil
			}
			if deferred != nil && (isDeferredAgentAsk(request) || isDeferredAgentRename(request) || isDeferredAgentArchive(request) || isDeferredAgentCreate(request) || isDeferredComputerUse(request)) {
				return startDeferredAgentIngress(ctx, controller, service, db, route.legacy(), now, epoch, request, deferred)
			}
			if len(promptHandlers) == 1 && promptHandlers[0] != nil && isAgentPromptIngress(request) {
				task, session, execute, release, _ := route(ctx, request, true)
				if release != nil {
					release()
				}
				if execute == nil || release == nil || task == "" || session != request.Session {
					return nil
				}
				return promptHandlers[0](ctx, service, task, request)
			}
			task, session, execute, release, _ := route(ctx, request, true)
			if execute == nil || release == nil {
				if release != nil {
					release()
				}
				return nil
			}
			outcome, found, readErr := readStableIngressReceipt(ctx, db, task, session, request, now, namespace, instance)
			release()
			if readErr != nil {
				outcome, found = ingressOutcome("uncertain", "the receipts store could not be read"), true
			}
			if found {
				_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
				return err
			}
			task, session, execute, release, certified := route(ctx, request, false)
			if release != nil {
				defer release()
			}
			if execute == nil || release == nil {
				return nil
			}
			if certified {
				owner := readIngressOwner{namespace: namespace, instance: instance, epoch: epoch}
				claimed, fenced, prior := reserveReadIngress(ctx, db, task, session, request, now, owner)
				outcome = prior
				if claimed {
					if !fenced {
						outcome = completeStableIngress(ctx, db, task, session, request, execute)
					} else {
						outcome = execute(ctx, request)
						if err := completeReadIngress(ctx, db, task, session, request, owner, outcome); err != nil {
							outcome = append(json.RawMessage(nil), stableIngressPending...)
						}
					}
				}
			} else {
				outcome = ServeStableIngress(ctx, db, task, session, request, now, execute)
			}
			_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
			return err
		})
		if err != nil {
			return err
		}
	}
	if deferred != nil {
		return deferred.reportFinished(ctx, controller, service, epoch)
	}
	return nil
}

// startDeferredAgentIngress runs under the controller ingress gate. It reserves
// durable ownership before transferring the effect to a bounded worker.
func startDeferredAgentIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, now, epoch uint64, request runtimeipc.ForwardedRequest, deferred *deferredIngressService) error {
	namespace, instance := controller.Identity()
	if !controller.TryTrackDeferredIngress(request.RequestID) {
		return nil
	}
	started := false
	defer func() {
		if !started {
			controller.FinishDeferredIngress(request.RequestID)
		}
	}()
	task, session, execute, release := route(ctx, request, true)
	if execute == nil || release == nil {
		if release != nil {
			release()
		}
		return nil
	}
	outcome, found, readErr := readStableIngressReceipt(ctx, db, task, session, request, now, namespace, instance)
	release()
	if readErr != nil {
		outcome, found = ingressOutcome("uncertain", "the receipts store could not be read"), true
	}
	var recovery *runtimeipc.InspectedIngress
	if found {
		eligible := isDeferredAgentAsk(request)
		if isDeferredAgentRename(request) {
			var exists bool
			if err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_rename_route_claims')`).Scan(&exists); err != nil {
				return err
			}
			if exists {
				if err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_rename_route_claims WHERE request_id=? AND task_id=? AND claimed_epoch=?)`, request.RequestID, task, strconv.FormatUint(epoch, 10)).Scan(&eligible); err != nil {
					return err
				}
			}
		}
		if eligible && string(outcome) == string(stableIngressPending) && service.SupportsCapability("service-ingress-grant-v1") {
			var tables int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_ask_owners')`).Scan(&tables); err != nil {
				return err
			}
			if tables == 1 {
				var priorEpoch string
				err := db.QueryRowContext(ctx, `SELECT o.epoch FROM go_stable_ask_owners o JOIN go_stable_ask_admissions a ON a.request_id=o.request_id WHERE o.request_id=? AND a.task_id=? AND a.subject_json!='null'`, request.RequestID, task).Scan(&priorEpoch)
				if err != nil && !errors.Is(err, sql.ErrNoRows) {
					return err
				}
				previous, parseErr := strconv.ParseUint(priorEpoch, 10, 64)
				// A restarted service in the same controller cannot take over its
				// own abandoned worker; report uncertainty instead of retrying it.
				if err == nil && parseErr == nil && previous != 0 && strconv.FormatUint(previous, 10) == priorEpoch && previous < epoch {
					var err error
					recovery, err = service.ServiceIngressInspect(ctx, epoch, session, request.RequestID)
					if err != nil {
						return err
					}
					if recovery != nil && (recovery.GrantAuthorized == nil || !*recovery.GrantAuthorized || recovery.GrantExpiresAtMS == nil || *recovery.GrantExpiresAtMS <= uint64(time.Now().UnixMilli())) {
						recovery = nil
					}
				}
			}
		}
		if recovery == nil {
			_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
			return err
		}
	}
	task, session, execute, release = route(ctx, request, false)
	if execute == nil || release == nil {
		if release != nil {
			release()
		}
		return nil
	}
	if recovery == nil {
		claimed, outcome := reserveStableIngress(ctx, db, task, session, request, now, execute, namespace, instance, strconv.FormatUint(epoch, 10))
		if !claimed {
			release()
			_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
			return err
		}
	}
	started = true
	request.DeferredExecution = true
	request.DeferredOwnerEpoch = epoch
	var workCtx context.Context
	var cancel context.CancelFunc
	deadline := request.DeadlineMS
	if recovery != nil && *recovery.GrantExpiresAtMS < deadline {
		deadline = *recovery.GrantExpiresAtMS
	}
	if deadline <= math.MaxInt64 {
		workCtx, cancel = context.WithDeadline(ctx, time.UnixMilli(int64(deadline)))
	} else {
		workCtx, cancel = context.WithCancel(ctx)
	}
	deferred.active[request.RequestID] = cancel
	go func() {
		defer release()
		defer controller.FinishDeferredIngress(request.RequestID)
		defer cancel()
		completion := runtimeipc.NewIngressCompletion()
		completionErr := errors.New("agent question outcome requires reconciliation")
		signalled := false
		defer func() {
			if !signalled {
				completion.Finish(completionErr)
			}
		}()
		work := runtimeipc.WithIngressAuthority(runtimeipc.WithIngressCompletion(workCtx, completion), runtimeipc.IngressAuthority{Request: request, Namespace: namespace, Instance: instance, Epoch: epoch})
		var outcome json.RawMessage
		if recovery != nil {
			work = runtimeipc.WithIngressRecovery(work, recovery)
			attempt := execute(work, request)
			var result struct {
				Outcome string `json:"outcome"`
				Result  struct {
					Type string `json:"type"`
				} `json:"result"`
			}
			validAsk := json.Unmarshal(attempt, &result) == nil && result.Outcome == "completed" && result.Result.Type == "agentAskResult"
			if !isDeferredAgentRename(request) && !validAsk {
				completion.Finish(completionErr)
				signalled = true
				select {
				case deferred.finished <- deferredIngressResult{requestID: request.RequestID, suppressReport: true}:
				case <-ctx.Done():
				}
				return
			}
			outcome = completeStableIngress(work, db, task, session, request, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return attempt })
			if isDeferredAgentRename(request) && string(outcome) == string(stableIngressPending) {
				completion.Finish(completionErr)
				signalled = true
				select {
				case deferred.finished <- deferredIngressResult{requestID: request.RequestID, suppressReport: true}:
				case <-ctx.Done():
				}
				return
			}
		} else {
			outcome = completeStableIngress(work, db, task, session, request, execute)
		}
		var result struct {
			Outcome string `json:"outcome"`
			Result  struct {
				Type string `json:"type"`
			} `json:"result"`
		}
		if json.Unmarshal(outcome, &result) == nil && result.Outcome == "completed" && result.Result.Type == "agentAskResult" {
			completionErr = nil
		}
		if recovery != nil && isDeferredAgentRename(request) && (result.Outcome == "failed" || result.Outcome == "completed" && result.Result.Type == "ack") {
			completionErr = nil
		}
		completion.Finish(completionErr)
		signalled = true
		select {
		case deferred.finished <- deferredIngressResult{requestID: request.RequestID, outcome: outcome}:
		case <-ctx.Done():
		}
	}()
	return nil
}

// RunStableIngressService runs until cancelled or a non-transport failure
// requires supervision. It reconnects torn service streams without acquiring
// another epoch or repeating an effect. The caller owns its lifetime and must
// provide a route resolver before starting it.
func RunStableIngressService(ctx context.Context, controller *runtimeipc.SharedController, db *sql.DB, route StableIngressRoute) error {
	if route == nil {
		return errors.New("runtime ingress service is not initialized")
	}
	return runCertifiedIngressService(ctx, controller, db, uncertifiedRoute(route), nil)
}

func runCertifiedIngressService(ctx context.Context, controller *runtimeipc.SharedController, db *sql.DB, route certifiedIngressRoute, steerRecovery agentSteerReportRecovery, promptHandlers ...agentPromptIngressHandler) error {
	if controller == nil || db == nil || route == nil || len(promptHandlers) > 1 {
		return errors.New("runtime ingress service is not initialized")
	}
	deferred := &deferredIngressService{finished: make(chan deferredIngressResult, 64), active: make(map[string]context.CancelFunc)}
	defer deferred.cancelAll()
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
		if err == nil && steerRecovery != nil {
			err = steerRecovery(ctx, service)
		}
		if err == nil {
			err = serviceCertifiedIngress(ctx, controller, service, db, route, uint64(time.Now().Unix()), 200, deferred, promptHandlers...)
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
