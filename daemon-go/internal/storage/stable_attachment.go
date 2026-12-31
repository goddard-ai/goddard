package storage

import (
	"context"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableRuntimeReader is an already authenticated controller using a shared
// epoch. Reattachment must never acquire a second epoch for another task.
type StableRuntimeReader interface {
	StableAcknowledger
	Reconcile(context.Context, uint64) (json.RawMessage, error)
	Events(context.Context, uint64, runtimeipc.EventCursor, uint64) (runtimeipc.EventPage, error)
}

// StableAttachment owns the replay cursor and transient projection state for
// one reconciled session. Managed attachments use its recovered dispatch
// gate and reconcile supported pending requests. Only explicitly verified agent
// ingress evidence is accepted; other resource claims block attachment.
type StableAttachment struct {
	mu                            sync.Mutex
	live                          *LiveSessions
	host                          StableRuntimeReader
	epoch                         uint64
	row                           StableLink
	state                         StableProjectionState
	stopped                       bool
	needsAck                      bool
	initialReplayThrough          uint64
	gate                          stableDispatchGate
	restored                      []StableRequestEvent
	restoredOpenings              []json.RawMessage
	initialConfigurationConfirmed bool
	agentEvidence                 *runtimeipc.AgentIngressEvidence
	agentRoot                     string
	agentPrepared                 *runtimeipc.AgentProvisioning
}

// ReattachStableRuntime only attaches to an existing durable link. The caller
// owns the task lifecycle gate and shared controller epoch; no provider is
// admitted or replaced. Unmanaged pending work and outstanding resources block attachment.
func (s *LiveSessions) ReattachStableRuntime(ctx context.Context, host StableRuntimeReader, epoch uint64, expected StableLink) (*StableAttachment, error) {
	return s.reattachStableRuntime(ctx, host, epoch, expected, false, nil)
}

func (s *LiveSessions) reattachStableRuntime(ctx context.Context, host StableRuntimeReader, epoch uint64, expected StableLink, allowHeld bool, opts *StableAdmissionOptions) (*StableAttachment, error) {
	return s.reattachStableRuntimeForRecovery(ctx, host, epoch, expected, allowHeld, opts, false)
}

func (s *LiveSessions) reattachStableRuntimeForRecovery(ctx context.Context, host StableRuntimeReader, epoch uint64, expected StableLink, allowHeld bool, opts *StableAdmissionOptions, terminated bool, evidence ...*runtimeipc.AgentIngressEvidence) (*StableAttachment, error) {
	if host == nil || s.db == nil {
		return nil, errors.New("stable runtime attachment is not initialized")
	}
	row, err := expected.normalized()
	if err != nil {
		return nil, err
	}
	if row.Status != "live" {
		return nil, errors.New("stable runtime link needs reconciliation")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if stored == nil || *stored != row {
		return nil, errors.New("stable runtime attachment owner changed")
	}
	if _, _, err := s.BeginSessionUpdate(ctx, row.SessionID); err != nil {
		return nil, err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	conn, err = s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	stored, err = LoadStableLink(ctx, conn, row.SessionID)
	var settled map[string]bool
	if err == nil {
		settled, err = loadStableSettledTurns(ctx, conn, row)
	}
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if stored == nil || *stored != row {
		return nil, errors.New("stable runtime attachment owner changed")
	}
	s.mu.Lock()
	track := s.updates[row.SessionID]
	if track == nil || track.reserved || track.cold || track.missingDetail || track.ephemeral {
		s.mu.Unlock()
		return nil, ErrSessionWriteConflict
	}
	snapshot, columns := cloneSession(s.sessions[row.SessionID]), cloneColumns(track.columns)
	s.mu.Unlock()
	if opts != nil {
		allowEmptyTask := opts.AutomationNewTask || (opts.BossCoordinator && opts.BossAuthorize != nil)
		if !sessionDetailLoaded(snapshot) || (!sessionStarted(snapshot) && !allowEmptyTask) || columns.ArchivedAt != nil {
			return nil, errors.New("stable runtime requires a saved active task")
		}
		if _, err := stableLaunchPayload(*opts, snapshot, columns); err != nil {
			return nil, err
		}
	}
	inventory, err := host.Reconcile(ctx, epoch)
	if err != nil {
		return nil, err
	}
	var acknowledged uint64
	var gate stableDispatchGate
	var details stableInventoryRequests
	if err = reconcileStableInventoryState(inventory, epoch, row, columns.Provider, &acknowledged, &gate, allowHeld, &details, terminated, evidence...); err != nil {
		return nil, err
	}
	if err = validateStableLaunchWithPreset(inventory, row, columns.Provider, jsonString(snapshot["runtime_mode"]), jsonString(snapshot["service_tier"]) == "fast", snapshot); err != nil {
		return nil, err
	}
	initialConfirmed := false
	if opts != nil {
		initial := opts.sessionOptions()
		initial.Model = nativeStableModel(columns.Provider, initial.Model, initial.ContextWindow)
		initialConfirmed, err = stableConfigurationConfirmed(columns.Provider, initial, details)
		if err != nil {
			return nil, err
		}
	}
	pending := StablePendingRequests{Through: details.HighWater, Unanswered: make(map[string]bool)}
	var restored []StableRequestEvent
	if len(details.RequestIDs) > 0 {
		reader, ok := host.(StablePendingReader)
		if !ok {
			return nil, errors.New("pending request reader is unavailable")
		}
		pending, err = ReconcileStablePendingRequests(ctx, reader, epoch, row, details.HighWater, details.OpenTurns, details.RequestIDs)
		if err != nil {
			return nil, err
		}
		for _, opening := range pending.Openings {
			if _, err = ProjectStableRequest(columns.Provider, opening); err != nil {
				return nil, err
			}
		}
		restored, err = ProjectStableRestoredRequests(columns.Provider, pending)
		if err != nil {
			return nil, err
		}
	}
	state := StableProjectionState{RequestThrough: pending.Through, UnansweredRequests: pending.Unanswered, SettledRuntimeTurns: settled}
	state.noteUnsettledAnswers(pending)
	if columns.Provider == "codex" {
		state.CodexThread, err = stableInventoryCodexThread(details.Effective)
		if err != nil {
			return nil, err
		}
	}
	var agent *runtimeipc.AgentIngressEvidence
	if len(evidence) > 0 && evidence[0] != nil {
		copied := *evidence[0]
		agent = &copied
	}
	return &StableAttachment{live: s, host: host, epoch: epoch, row: row, needsAck: acknowledged < row.AppliedSeq, initialReplayThrough: details.HighWater, gate: gate, state: state, restored: restored, restoredOpenings: pending.Restore, initialConfigurationConfirmed: initialConfirmed, agentEvidence: agent}, nil
}

// Poll reads one host page and commits it. Any failure permanently stops this
// attachment; a new controller must reconcile recorded truth before retrying.
func (a *StableAttachment) Poll(ctx context.Context, waitMS, nowSeconds, nowMillis uint64, newID func() (string, error)) (StablePageResult, error) {
	return a.poll(ctx, waitMS, nowSeconds, nowMillis, newID, nil, nil, nil)
}

func (a *StableAttachment) poll(ctx context.Context, waitMS, nowSeconds, nowMillis uint64, newID func() (string, error), notify func([]StableDriverEvent), wantsSnapshot func() bool, prepare func(context.Context, []json.RawMessage) (autoApprovalResults, error), ignored ...map[string]bool) (StablePageResult, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.stopped {
		return StablePageResult{}, errors.New("stable runtime attachment is stopped")
	}
	cursor := runtimeipc.EventCursor{SessionID: a.row.RuntimeSessionID, Generation: a.row.Generation, Applied: a.row.AppliedSeq}
	if a.needsAck {
		if err := a.live.ackStableCursor(ctx, a.host, a.epoch, a.row, cursor); err != nil {
			a.stopped = true
			return StablePageResult{}, err
		}
		a.needsAck = false
	}
	page, err := a.host.Events(ctx, a.epoch, cursor, waitMS)
	if err != nil {
		a.stopped = true
		return StablePageResult{}, err
	}
	suppressed := make(map[string]bool, len(a.state.SettledRuntimeTurns))
	for id := range a.state.SettledRuntimeTurns {
		suppressed[id] = true
	}
	if len(ignored) > 0 {
		for id := range ignored[0] {
			suppressed[id] = true
		}
	}
	nextGate, err := a.gate.afterPage(page.Events, suppressed)
	if err != nil {
		a.stopped = true
		return StablePageResult{}, err
	}
	last, err := validateStablePage(a.row, page)
	if err != nil {
		a.stopped = true
		return StablePageResult{}, err
	}
	var autoResolved autoApprovalResults
	if prepare != nil {
		autoResolved, err = prepare(ctx, page.Events)
		if err != nil {
			a.stopped = true
			return StablePageResult{}, err
		}
	}
	stateBefore := a.state
	if len(ignored) > 0 {
		stateBefore.IgnoredRuntimeTurns = ignored[0]
	}
	stateBefore.AutoResolvedRequests = autoResolved
	result, state, err := a.live.applyStableLivePage(ctx, a.host, a.epoch, a.row, page, nowSeconds, nowMillis, newID, stateBefore, notify, wantsSnapshot)
	if err != nil {
		a.stopped = true
		return result, err
	}
	result.caughtUp = last == page.HighWater
	if result.Committed {
		a.row.AppliedSeq = result.Sequence
		state.AutoResolvedRequests = nil
		state.IgnoredRuntimeTurns = nil
		a.state = state
		a.gate = nextGate
		for _, raw := range page.Events {
			var event struct {
				Event struct {
					Kind   string `json:"kind"`
					TurnID string `json:"turnId"`
				} `json:"event"`
			}
			if json.Unmarshal(raw, &event) == nil {
				if event.Event.Kind == "turnCompleted" || event.Event.Kind == "turnCancelled" {
					a.state.SettledRuntimeTurns[event.Event.TurnID] = true
					if result.endedTurns == nil {
						result.endedTurns = make(map[string]bool)
					}
					result.endedTurns[event.Event.TurnID] = true
				}
				if event.Event.Kind == "terminated" {
					a.stopped = true
					result.Terminated = true
				}
			}
		}
	}
	if result.AckErr != nil {
		a.stopped = true
	}
	return result, nil
}

func validateStableInventory(raw json.RawMessage, epoch uint64, row StableLink, provider string, ackOut *uint64) error {
	return reconcileStableInventory(raw, epoch, row, provider, ackOut, nil, false, nil)
}

type stableInventoryRequests struct {
	HighWater             uint64
	OpenTurns, RequestIDs []string
	Effective             json.RawMessage
	Requested             json.RawMessage
	RequestedRevision     json.RawMessage
}

func reconcileStableInventory(raw json.RawMessage, epoch uint64, row StableLink, provider string, ackOut *uint64, gateOut *stableDispatchGate, allowHeld bool, details *stableInventoryRequests, evidence ...*runtimeipc.AgentIngressEvidence) error {
	return reconcileStableInventoryState(raw, epoch, row, provider, ackOut, gateOut, allowHeld, details, false, evidence...)
}

func reconcileStableInventoryState(raw json.RawMessage, epoch uint64, row StableLink, provider string, ackOut *uint64, gateOut *stableDispatchGate, allowHeld bool, details *stableInventoryRequests, terminated bool, evidence ...*runtimeipc.AgentIngressEvidence) error {
	fields, err := strictFields(raw, "runtimeInstance", "epoch", "sessions")
	if err != nil {
		return errors.New("invalid runtime inventory")
	}
	var instance string
	var gotEpoch *uint64
	var sessions []json.RawMessage
	if json.Unmarshal(fields["runtimeInstance"], &instance) != nil || json.Unmarshal(fields["epoch"], &gotEpoch) != nil || gotEpoch == nil || *gotEpoch != epoch || json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return errors.New("invalid runtime inventory")
	}
	instance, err = wireuuid.Normalize(instance)
	if err != nil || instance != row.RuntimeInstance {
		return errors.New("runtime inventory instance mismatch")
	}
	found := false
	for _, rawSession := range sessions {
		entry, e := strictFields(rawSession, "session", "adapter", "status", "highWater", "acknowledged", "pendingRequests", "heldCommands", "pendingIngress", "claims", "openTurns", "effective", "requested", "requestedRevision")
		if e != nil {
			return errors.New("invalid runtime session inventory")
		}
		sref, e := strictFields(entry["session"], "sessionId", "generation")
		if e != nil {
			return errors.New("invalid runtime session identity")
		}
		var id string
		var generation *uint64
		if json.Unmarshal(sref["sessionId"], &id) != nil || json.Unmarshal(sref["generation"], &generation) != nil || generation == nil {
			return errors.New("invalid runtime session identity")
		}
		id, e = wireuuid.Normalize(id)
		if e != nil {
			return errors.New("invalid runtime session identity")
		}
		if id != row.RuntimeSessionID {
			continue
		}
		if found {
			return errors.New("duplicate runtime session identity")
		}
		found = true
		status, e := strictFields(entry["status"], "state")
		var high, acknowledged, held *uint64
		var ingress, claims, pendingRaw []json.RawMessage
		var open, pending []string
		expectedState := "live"
		if terminated {
			expectedState = "terminated"
		}
		if e != nil || jsonString(status["state"]) != expectedState || *generation != row.Generation || jsonString(entry["adapter"]) != provider || json.Unmarshal(entry["highWater"], &high) != nil || high == nil || json.Unmarshal(entry["acknowledged"], &acknowledged) != nil || acknowledged == nil || json.Unmarshal(entry["heldCommands"], &held) != nil || held == nil || json.Unmarshal(entry["pendingRequests"], &pendingRaw) != nil || pendingRaw == nil || json.Unmarshal(entry["pendingIngress"], &ingress) != nil || ingress == nil || json.Unmarshal(entry["claims"], &claims) != nil || claims == nil || json.Unmarshal(entry["openTurns"], &open) != nil || open == nil {
			return errors.New("runtime session requires reconciliation")
		}
		for _, raw := range pendingRaw {
			var id *string
			if json.Unmarshal(raw, &id) != nil || id == nil {
				return errors.New("invalid pending runtime request identity")
			}
			pending = append(pending, *id)
		}
		var agent *runtimeipc.AgentIngressEvidence
		if len(evidence) > 0 {
			agent = evidence[0]
		}
		if *high < row.AppliedSeq || *acknowledged > row.AppliedSeq || (!allowHeld && *held != 0) || (!allowHeld && len(pending) != 0) || !validAgentIngressInventory(row, ingress, claims, agent) {
			return errors.New("runtime session has unreconciled work")
		}
		gate := stableDispatchGate{inherited: make(map[string]struct{}), releasePending: *held > 0}
		for _, rawID := range open {
			turn, err := wireuuid.Normalize(rawID)
			if err != nil {
				return errors.New("invalid runtime open turn")
			}
			if _, exists := gate.inherited[turn]; exists {
				return errors.New("duplicate runtime open turn")
			}
			gate.inherited[turn] = struct{}{}
			if gate.active == "" {
				gate.active = turn
			}
		}
		if details != nil {
			details.HighWater, details.OpenTurns, details.RequestIDs = *high, open, pending
			details.Effective = append(json.RawMessage(nil), entry["effective"]...)
			details.Requested = append(json.RawMessage(nil), entry["requested"]...)
			details.RequestedRevision = append(json.RawMessage(nil), entry["requestedRevision"]...)
		}
		if ackOut != nil {
			*ackOut = *acknowledged
		}
		if gateOut != nil {
			*gateOut = gate
		}
	}
	if !found {
		return errors.New("recorded runtime session is unavailable")
	}
	return nil
}

// validateStableLaunch refuses to relabel a surviving provider's immutable
// permission policy. Inventory identity and uniqueness are validated first.
func validateStableLaunch(inventory json.RawMessage, row StableLink, provider, mode string, fast bool) error {
	return validateStableLaunchWithPreset(inventory, row, provider, mode, fast, nil)
}

func validateStableLaunchWithPreset(inventory json.RawMessage, row StableLink, provider, mode string, fast bool, session map[string]json.RawMessage) error {
	fields, err := strictFields(inventory, "sessions")
	if err != nil {
		return errors.New("invalid runtime inventory")
	}
	var sessions []json.RawMessage
	if json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return errors.New("invalid runtime inventory")
	}
	for _, raw := range sessions {
		entry, err := strictFields(raw, "session", "launch")
		if err != nil {
			return errors.New("invalid runtime inventory")
		}
		identity, err := strictFields(entry["session"], "sessionId")
		if err != nil {
			return errors.New("invalid runtime inventory")
		}
		id, err := wireuuid.Normalize(jsonString(identity["sessionId"]))
		if err != nil {
			return errors.New("invalid runtime inventory")
		}
		if id != row.RuntimeSessionID {
			continue
		}
		launch, err := strictFields(entry["launch"], "approvalPolicy", "sandbox", "accessMode", "runtimeMode", "serviceTier", "agentPreset")
		if err != nil {
			return errors.New("surviving runtime launch permissions are unavailable")
		}
		if oneOf(provider, "fx", "antigravity", "claude", "amp", "pi", "ohMyPi", "copilot", "deepSeek", "openCode", "muse") && (ValidateStableProviderMode(provider, mode) != nil || jsonString(launch["runtimeMode"]) != mode) {
			return errors.New("surviving runtime has different permissions; confirmed stop is required")
		}
		if preset := session["agent_preset"]; session != nil && (saveNonNull(preset) != saveNonNull(launch["agentPreset"]) || jsonString(preset) != jsonString(launch["agentPreset"])) {
			return errors.New("surviving runtime has a different agent preset")
		}
		if provider == "amp" && (jsonString(launch["serviceTier"]) == "fast") != fast {
			return errors.New("surviving Amp runtime has a different service tier")
		}
		if provider == "droid" {
			desired, err := droidAccessMode(mode)
			if err != nil || jsonString(launch["accessMode"]) != desired {
				return errors.New("surviving runtime has different permissions; confirmed stop is required")
			}
		}
		if provider == "codex" {
			approval, sandbox, err := stableCodexPolicy(mode)
			if err != nil || jsonString(launch["approvalPolicy"]) != approval || jsonString(launch["sandbox"]) != sandbox {
				return errors.New("surviving runtime has different permissions; confirmed stop is required")
			}
		}
		return nil
	}
	return errors.New("recorded runtime session is unavailable")
}

// The caller holds the task lifecycle gate across attachment replacement. The
// shared write gate also excludes tracked writes while the owner is checked.
func (s *LiveSessions) ackStableCursor(ctx context.Context, host StableAcknowledger, epoch uint64, row StableLink, cursor runtimeipc.EventCursor) error {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	_ = conn.Close()
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return errors.New("stable runtime attachment owner changed")
	}
	return host.Acknowledge(ctx, epoch, cursor)
}
