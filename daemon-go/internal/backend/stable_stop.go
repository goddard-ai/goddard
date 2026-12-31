package backend

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableStopper interface {
	TaskID() string
	StopCurrentAndNotify(context.Context, string, uint64, storage.StopLabels, func() (string, error), func(error)) (runtimeipc.CommandReceipt, error)
}
type stableStopRoute struct {
	lastActive       time.Time
	scopedMCP        storage.ScopedMCP
	mu               sync.Mutex
	settingsGate     chan struct{}
	retired          chan struct{}
	runtime          string
	cwd              string
	computer         *computerKernel
	index            *workspaceIndex
	owner            stableStopper
	pump             *runtimeEventPump
	queuePump        *runtimeEventPump // guarded by StableRuntimeBackend.mu
	composer         storage.ComposerAuthority
	reports          storage.ReportAuthority
	counselQueue     storage.CounselQueueAuthority
	bossQueueContext storage.BossQueueContext
	observePlan      func(string, json.RawMessage) bool
	planBlocked      bool
	localQueue       bool
	queueReady       bool // guarded by route.mu; route activation completed
	// Recovery requires restored requests and initial replay to have completed.
	recoveryReady bool

	// Set at binding from the admitted provider and authenticated host.
	userInputActions bool
	userSteer        bool
}

// StableRuntimeBackend connects prompt and cancel commands to explicitly bound
// stable runtimes. It is experimental: the owning daemon must bind and retire routes,
// provide localized labels, and integrate the other runtime commands.
type StableRuntimeBackend struct {
	MemoryRecovery       *storage.MemoryRecovery
	Maps                 *ProjectMaps
	localPromptWake      chan localPromptWake
	createAgentTask      *agentTaskCreator
	SidebarBoss          *SidebarBoss
	StopRemovedEmployees func(context.Context, []string)
	IdleGate             *transport.IdleShutdownGate
	// One winner per session, goal and turn for the lifetime of this daemon.
	goalClaims  sync.Map
	Hub         *transport.Hub
	Sessions    *storage.LiveSessions
	Scratch     *storage.ScratchStore
	Plans       *storage.PlanDeliveryStore
	Projectless *storage.ProjectlessStore
	// RecoveryWindow reads a latest indexed page while the task route is held.
	RecoveryWindow func(context.Context, storage.TranscriptWindowRequest) (*storage.TranscriptWindow, error)
	Start          *StableStartConfig
	// ResourceManager coordinates removals with any separately attached owner.
	// When Start is configured its manager supplies the same coordination.
	ResourceManager     *storage.StableRuntimeManager
	Labels              storage.StopLabels
	Fallback            transport.RequestBackend
	RetireTerminals     func(tasks []string, workspace string)
	ResolveForkBinary   func(context.Context, string) (string, error)
	CheckpointWorkspace *WorkspaceFileBackend
	// Experimental: caller must supply the agent-tools setting and lifecycle.
	AgentAskEnabled func() bool
	// ExperimentalAgentQueueDrain is only for an owner that provides queue
	// wakeups, startup recovery and user-stop reconciliation.
	ExperimentalAgentQueueDrain bool
	Now                         func() uint64
	NewID                       func() (string, error)
	computerWorkers             sync.WaitGroup
	computerStopping            bool
	lifecycle                   sync.RWMutex
	mu                          sync.Mutex
	routes                      map[string]*stableStopRoute
	taskLifecycles              map[string]*taskLifecycle
}

// StableStopBackend retains the earlier experimental name.
type StableStopBackend = StableRuntimeBackend

// Reject new work synchronously with route removal. Pipe teardown and
// process reaping stay off the backend lock.
func (r *stableStopRoute) retire() {
	if r.computer != nil {
		r.computer.invalidate()
	}
	if r.scopedMCP != nil {
		r.scopedMCP.Revoke()
	}
	close(r.retired)
}

// Bind installs the task's current daemon runtime and sequences its events.
// Replacement waits for an in-flight Stop on the previous route.
func (b *StableRuntimeBackend) Bind(taskID, runtimeID string, owner stableStopper) error {
	b.lifecycle.RLock()
	defer b.lifecycle.RUnlock()
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return err
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return err
	}
	if err := b.ensureSessionNotRemoved(task); err != nil {
		return err
	}
	if b.Hub == nil || owner == nil || owner.TaskID() != task {
		return errors.New("stable stop route is invalid")
	}
	next := &stableStopRoute{lastActive: time.Now(), runtime: runtime, owner: owner, settingsGate: make(chan struct{}, 1), retired: make(chan struct{})}
	for {
		b.mu.Lock()
		old := b.routes[task]
		if old == nil {
			if b.routes == nil {
				b.routes = make(map[string]*stableStopRoute)
			}
			b.routes[task] = next
			b.Hub.BeginRuntime(task, runtime)
			b.mu.Unlock()
			return nil
		}
		b.mu.Unlock()
		old.mu.Lock()
		b.mu.Lock()
		if b.routes[task] != old {
			b.mu.Unlock()
			old.mu.Unlock()
			continue
		}
		if old.runtime == runtime {
			b.mu.Unlock()
			old.mu.Unlock()
			return errors.New("stable runtime identity is already bound")
		}
		b.routes[task] = next
		old.retire()
		if old.pump != nil {
			old.pump.cancel()
		}
		b.Hub.BeginRuntime(task, runtime)
		b.mu.Unlock()
		old.mu.Unlock()
		return nil
	}
}

// Unbind cannot retire a newer route with a different runtime identity.
func (b *StableRuntimeBackend) Unbind(taskID, runtimeID string) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.routes[task] == route && route.runtime == runtime {
		delete(b.routes, task)
		route.retire()
		if route.pump != nil {
			route.pump.cancel()
		}
		b.Hub.EndRuntime(task, &runtime)
	}
}

func (b *StableRuntimeBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind == "claimManagedGoalTurn" {
		if agent != "" {
			return nil, errors.New("managed goal claims require user authority")
		}
		fields, err := exactObject(request.Command, "type", "goalId", "turnId")
		if err != nil {
			return nil, err
		}
		var key [3]string
		key[0], err = wireuuid.Normalize(request.SessionID)
		if err != nil {
			return nil, err
		}
		for i, field := range []string{"goalId", "turnId"} {
			var id string
			if json.Unmarshal(fields[field], &id) != nil {
				return nil, errors.New("invalid managed goal claim")
			}
			key[i+1], err = wireuuid.Normalize(id)
			if err != nil {
				return nil, err
			}
		}
		_, claimed := b.goalClaims.LoadOrStore(key, struct{}{})
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "managedGoalTurnClaimed", "claimed": !claimed}})
	}
	if kind == "saveLandingReceipt" {
		if agent != "" {
			return nil, errors.New("landing receipts require user authority")
		}
		fields, err := exactObject(request.Command, "type", "historyGeneration", "receipt", "settled")
		if err != nil {
			return nil, err
		}
		var generation *uint64
		var settled *bool
		if json.Unmarshal(fields["historyGeneration"], &generation) != nil || generation == nil ||
			json.Unmarshal(fields["settled"], &settled) != nil || settled == nil {
			return nil, errors.New("invalid landing receipt request")
		}
		if b.Sessions == nil {
			return nil, errors.New("landing receipt store is unavailable")
		}
		if err := b.Sessions.SaveLandingReceipt(ctx, request.SessionID, *generation, fields["receipt"], *settled); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "rewindSessionToMessage" {
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.rewindSessionResponse(ctx, request)
	}
	if kind == "forkSessionFromResponse" {
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.forkSessionResponse(ctx, request)
	}
	if kind == "agentPrompt" {
		return b.clientPrompt(ctx, request, agent)
	}
	if kind == "agentCreateSession" {
		return b.createChild(ctx, request, agent)
	}
	if kind == "agentProjectMap" {
		return b.projectMap(ctx, request, agent)
	}
	if kind == "agentAsk" {
		return b.handleAgentAsk(ctx, request, agent)
	}
	if agent == "" && (kind == "respondUserInput" || kind == "clarifyUserInput" || kind == "cancelUserInput") {
		if handled, err := b.tryResolveAgentAsk(ctx, request, kind); handled || err != nil {
			if err != nil {
				return nil, err
			}
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
	}
	if kind == "start" && b.Start != nil {
		return b.handleStart(ctx, request, agent)
	}
	if kind == "attachSession" {
		return b.handleAttachSession(request, agent)
	}
	if kind == "setTaskView" {
		return b.handleTaskView(ctx, request, agent)
	}
	if kind == "closeSession" {
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if _, err := exactObject(request.Command, "type"); err != nil {
			return nil, err
		}
		runtime, err := wireuuid.Normalize(request.RuntimeID)
		if err != nil {
			return nil, err
		}
		if runtime == nilTask {
			runtime = ""
		}
		release, err := b.LockBossTaskLifecycles(ctx, request.SessionID)
		if err != nil {
			return nil, err
		}
		defer release()
		if err := b.retireRuntimeSetMatching([]string{request.SessionID}, func() error { return nil }, true, runtime); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "removeProject" {
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		fields, err := exactObject(request.Command, "type", "projectId")
		if err != nil {
			return nil, err
		}
		var project string
		if err := json.Unmarshal(fields["projectId"], &project); err != nil {
			return nil, err
		}
		if err := b.removeProject(ctx, project); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "removeSession" {
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if err := b.RemoveSessionTreeAndDetachRuntimes(ctx, request.SessionID); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	control := false
	switch kind {
	case "applyOptions", "cancel", "compact", "goal", "prompt", "promptWithConfiguration", "steer", "respond", "respondUserInput", "clarifyUserInput", "cancelUserInput":
	case "cancelComputerUse", "refreshBackgroundWork", "stopBackgroundWork", "runComputerTool", "rejectComputerTool", "rollback", "fork":
		control = true
	default:
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if kind == "prompt" || kind == "steer" || kind == "promptWithConfiguration" {
		if err := b.MemoryRecovery.CheckAdmission(request.SessionID); err != nil {
			return nil, err
		}
	}
	if b.Hub == nil {
		return nil, errors.New("stable stop backend is unavailable")
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	runtime, err := wireuuid.Normalize(request.RuntimeID)
	if err != nil {
		return nil, err
	}
	if cancellation := transport.CancellationFromContext(ctx); cancellation != nil && cancellation.SignalledOperationSettled() {
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		if kind == "promptWithConfiguration" {
			return configurationRejected("daemon session is not running"), nil
		}
		return nil, errors.New("daemon session is not running")
	}
	if kind == "runComputerTool" && b.Sessions != nil {
		if err := b.Sessions.CheckComputerControl(ctx, task); err != nil {
			return nil, err
		}
	}
	if kind == "applyOptions" || kind == "promptWithConfiguration" {
		var stopped <-chan struct{}
		if cancellation := transport.CancellationFromContext(ctx); cancellation != nil {
			stopped = cancellation.Done()
		}
		select {
		case route.settingsGate <- struct{}{}:
			defer func() { <-route.settingsGate }()
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-route.retired:
			if kind == "promptWithConfiguration" {
				return configurationRejected("the selected runtime was replaced before this prompt could start"), nil
			}
			return nil, errors.New("daemon runtime was replaced")
		case <-stopped:
			if kind == "applyOptions" {
				return json.RawMessage(`{"status":"ok","payload":{"type":"optionsApplied","applied":false}}`), nil
			}
			// A stopped prompt still records ordinary input without dispatch.
		}
	}
	route.mu.Lock()
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	if !current {
		route.mu.Unlock()
		if kind == "promptWithConfiguration" {
			return configurationRejected("the selected runtime was replaced before this prompt could start"), nil
		}
		return nil, errors.New("daemon runtime was replaced")
	}
	route.lastActive = time.Now()
	if kind == "applyOptions" {
		return b.handleStableOptions(ctx, task, runtime, route, request.Command)
	}
	if kind == "promptWithConfiguration" {
		return b.handleConfiguredPrompt(ctx, task, runtime, route, request)
	}
	defer route.mu.Unlock()
	if control {
		reply, err := stableDriverControl(kind, request.Command)
		if err == nil && kind == "cancelComputerUse" && route.computer != nil {
			route.computer.cancel()
		}
		return reply, err
	}
	if kind == "goal" {
		request.SessionID = task
		return b.handleStableGoal(ctx, route, request)
	}
	if kind == "steer" {
		result, err := b.handleUserSteer(ctx, task, runtime, route, request.Command)
		if err == nil {
			if owner, ok := route.owner.(interface{ ResumeAgentQueueAfterUserSteer() error }); ok {
				err = owner.ResumeAgentQueueAfterUserSteer()
			}
		}
		return result, err
	}
	if kind == "respond" || kind == "respondUserInput" || kind == "clarifyUserInput" || kind == "cancelUserInput" {
		request.SessionID = task
		return b.handleStableResponse(ctx, route, request, kind)
	}
	if kind != "cancel" {
		return b.handlePrompt(ctx, task, runtime, route, request, kind, nil, false, false)
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	commandID, err := newID()
	if err != nil {
		return nil, err
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	notified := false
	var persistErr error
	receipt, stopErr := route.owner.StopCurrentAndNotify(ctx, commandID, now, b.Labels, newID, func(err error) {
		notified = true
		persistErr = err
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnCancelled", Payload: json.RawMessage("null")}, true)
	})
	if !notified {
		if stopErr == nil {
			return nil, errors.New("user stop did not complete")
		}
		return nil, stopErr
	}
	if persistErr != nil {
		return nil, persistErr
	}
	if stopErr != nil {
		payload, _ := json.Marshal("runtime cancellation outcome is uncertain: " + stopErr.Error())
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "error", Payload: payload}, true)
	} else {
		var disposition struct {
			State  string `json:"state"`
			Code   string `json:"code"`
			Detail string `json:"detail"`
		}
		if json.Unmarshal(receipt.Disposition, &disposition) == nil && (disposition.State == "rejected" || disposition.State == "uncertain") {
			payload, _ := json.Marshal("runtime cancellation " + disposition.State + ": " + disposition.Detail)
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "error", Payload: payload}, true)
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func runtimeUUID() (string, error) {
	var data [16]byte
	if _, err := rand.Read(data[:]); err != nil {
		return "", err
	}
	data[6] = (data[6] & 0x0f) | 0x40
	data[8] = (data[8] & 0x3f) | 0x80
	value := hex.EncodeToString(data[:])
	return value[:8] + "-" + value[8:12] + "-" + value[12:16] + "-" + value[16:20] + "-" + value[20:], nil
}

// RuntimeCount reports the number of live provider routes owned by the daemon.
func (b *StableRuntimeBackend) RuntimeCount() int {
	b.mu.Lock()
	defer b.mu.Unlock()
	return len(b.routes)
}
