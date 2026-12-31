package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"path/filepath"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableAdmissionOptions describes the qualified launch boundary. Unsupported
// product features must be declared by the caller and are refused until their
// runtime ownership paths are ported.
type StableAdmissionOptions struct {
	ScopedMCP                                                       ScopedMCP
	Provider, Mode, CWD, Binary                                     string
	Model, ReasoningEffort, ContextWindow, ServiceTier, AgentPreset *string
	EnsureOpenCode                                                  func(context.Context) error
	ValidateConfiguration                                           bool
	PersistentCodex                                                 bool
	ResumeCursor                                                    json.RawMessage
	MCP                                                             MCPLaunch
	ProviderCursor, Sandbox, ComputerUse, Agent, Ephemeral          bool
	Subagents                                                       subagents.Choices
	AgentLaunch                                                     *StableAgentLaunch
	// BossAuthorize verifies the admitted generation in the launch fence transaction.
	BossAuthorize     func(context.Context, *sql.Conn) error
	BossCoordinator   bool
	AutomationNewTask bool
	agentPrepared     *runtimeipc.AgentProvisioning
}

// ScopedMCP delays credential activation until the managed launch fence
// has committed. The route owner releases it on startup failure or retirement.
type ScopedMCP interface {
	Bind(instance, session string) MCPLaunch
	Activate()
	Revoke()
}

// MCPLaunch is the authorized per-launch integration configuration.
type MCPLaunch struct {
	Stdio      []MCPStdioServer
	HTTP       map[string]string
	ProxyToken string
}

func (m MCPLaunch) Configured() bool {
	return len(m.Stdio) != 0 || len(m.HTTP) != 0
}

// MCPStdioServer is the controller-owned configuration sent to the host.
type MCPStdioServer struct {
	ID      string            `json:"id"`
	Command string            `json:"command"`
	Args    []string          `json:"args,omitempty"`
	Env     map[string]string `json:"env,omitempty"`
}

// StableAgentLaunch contains the caller-owned, non-secret provisioning inputs.
// The caller must start ingress supervision before dispatching work. Reservation
// anchoring and product-surface instructions remain the owning daemon's duties.
type StableAgentLaunch struct {
	HelperPath, DescriptorDir, ParentTask, DeveloperInstructions string
	// ReconcileClaims is supplied by the daemon that owns the resource broker.
	// It must verify and reanchor reservations before returning their identities.
	ReconcileClaims StableAgentClaims
	// Preserve the original launch when upgrading a running pre-agent session.
	AllowExistingWithoutAgent bool
}

type StableAgentClaims func(context.Context, *runtimeipc.Client, uint64, string, string, runtimeipc.SessionRef, runtimeipc.AgentProvisioning, bool) ([]string, error)

func (opts StableAdmissionOptions) sessionOptions() StableSessionOptions {
	return StableSessionOptions{Provider: opts.Provider, Mode: opts.Mode, Model: opts.Model, ReasoningEffort: opts.ReasoningEffort, ContextWindow: opts.ContextWindow, ServiceTier: opts.ServiceTier}
}

func stableLaunchPayload(opts StableAdmissionOptions, session map[string]json.RawMessage, columns SessionColumns) (json.RawMessage, error) {
	if opts.Provider != columns.Provider || opts.Mode != jsonString(session["runtime_mode"]) || (opts.ValidateConfiguration && (!sameOptionalString(opts.Model, columns.Model) || !sameOptionalString(opts.ReasoningEffort, columns.ReasoningEffort))) {
		return nil, errors.New("stable runtime launch does not match the task")
	}
	if metadataBool(session, "quarantined") || metadataString(session, "environment") == "sandbox" {
		return nil, errors.New("this task requires a sandbox runtime")
	}
	if opts.ProviderCursor || opts.Sandbox || opts.ComputerUse || (opts.Subagents != nil && !subagents.Supported(opts.Provider)) || (opts.Agent && opts.agentPrepared == nil) || opts.Ephemeral || metadataBool(session, "sandboxed") || metadataBool(session, "incognito") {
		return nil, errors.New("stable runtime launch feature is not yet supported")
	}
	if columns.BossManaged != (opts.BossAuthorize != nil) || metadataBool(session, "boss_managed") != columns.BossManaged {
		return nil, errors.New("runtime launch does not match the task's Boss authority")
	}
	var savedWindow *string
	if saveNonNull(session["context_window"]) && json.Unmarshal(session["context_window"], &savedWindow) != nil {
		return nil, errors.New("invalid saved context window")
	}
	if !ValidStableWindow(opts.Provider, columns.Model, opts.ContextWindow) || !sameOptionalString(savedWindow, opts.ContextWindow) {
		return nil, errors.New("stable runtime context window is unsupported or does not match the task")
	}
	var savedTier *string
	if saveNonNull(session["service_tier"]) && json.Unmarshal(session["service_tier"], &savedTier) != nil {
		return nil, errors.New("invalid saved service tier")
	}
	if !ValidStableTier(opts.Provider, opts.ServiceTier) || !sameOptionalString(savedTier, opts.ServiceTier) {
		return nil, errors.New("stable runtime service tier is unsupported or does not match the task")
	}
	var preset *string
	if saveNonNull(session["agent_preset"]) && json.Unmarshal(session["agent_preset"], &preset) != nil {
		return nil, errors.New("invalid saved agent preset")
	}
	if !sameOptionalString(preset, opts.AgentPreset) || preset != nil && (!oneOf(opts.Provider, "openCode", "deepSeek", "copilot") || strings.TrimSpace(*preset) == "" || strings.ContainsRune(*preset, 0)) {
		return nil, errors.New("agent preset is unsupported or does not match the task")
	}
	saved, err := LaunchCursor(opts.Provider, session["provider_cursor"])
	if err != nil {
		return nil, err
	}
	requested, err := LaunchCursor(opts.Provider, opts.ResumeCursor)
	if err != nil {
		return nil, err
	}
	resume, err := stableResumeID(opts.Provider, opts.PersistentCodex, saved, requested)
	if err != nil {
		return nil, err
	}
	if saveNonNull(session["pending_provider_context"]) {
		_, hasContext, err := pendingPromptContext(session)
		if err != nil {
			return nil, err
		}
		if !hasContext {
			return nil, errors.New("stable runtime launch feature is not yet supported")
		}
	}
	if opts.CWD == "" {
		return nil, errors.New("stable runtime working directory is required")
	}
	var launch map[string]any
	switch {
	case stableACPProvider(opts.Provider):
		launch = map[string]any{"cwd": opts.CWD}
		if opts.MCP.Configured() && oneOf(opts.Provider, "deepSeek", "openCode") {
			if opts.Provider == "openCode" && len(opts.MCP.Stdio) > 0 {
				return nil, errors.New("OpenCode requires HTTP integrations")
			}
			launch["bridgeMcp"] = opts.MCP
		} else if opts.MCP.Configured() {
			if !oneOf(opts.Provider, "cursor", "devin", "droid", "fx", "grok", "kimi", "goose") {
				return nil, errors.New("unsupported ACP integration delivery")
			}
			servers, err := opts.MCP.acpStdio()
			if err != nil {
				return nil, err
			}
			if len(servers) > 0 {
				launch["stdioServers"] = servers
			}
			if len(opts.MCP.HTTP) > 0 {
				if opts.MCP.ProxyToken == "" {
					return nil, errors.New("ACP HTTP integrations require a proxy credential")
				}
				launch["httpMcp"] = map[string]any{"servers": opts.MCP.HTTP, "token": opts.MCP.ProxyToken}
			}
		}
		if preset != nil {
			launch["agentPreset"] = *preset
		}
		if oneOf(opts.Provider, "pi", "ohMyPi", "muse") && saved != nil {
			launch["resumeSession"] = saved
		}
		if opts.Provider == "amp" && fastTier(opts.ServiceTier) {
			launch["serviceTier"] = "fast"
		}
		if opts.Provider == "amp" && resume != "" {
			launch["resumeThreadId"] = resume
		}
		if opts.Provider != "amp" && resume != "" {
			launch["resumeSessionId"] = resume
		}
		if opts.Provider == "droid" {
			launch["accessMode"], err = droidAccessMode(opts.Mode)
			if err != nil {
				return nil, err
			}
		} else if err := ValidateStableProviderMode(opts.Provider, opts.Mode); err != nil {
			return nil, err
		}
		if oneOf(opts.Provider, "fx", "antigravity", "claude", "amp", "pi", "ohMyPi", "copilot", "deepSeek", "openCode", "muse") {
			// Several permission policies share a native mode. Preserve
			// the exact selection for reattachment and automatic approvals.
			launch["runtimeMode"] = opts.Mode
			if opts.Subagents != nil {
				launch["subagentChoices"] = opts.Subagents
			}
		}
		if opts.Provider != "devin" {
			if !filepath.IsAbs(opts.Binary) {
				return nil, errors.New("stable ACP requires an absolute executable path")
			}
			launch["binary"] = opts.Binary
		}
	case opts.Provider == "codex":
		if opts.Binary == "" {
			return nil, errors.New("stable Codex binary is required")
		}
		approval, sandbox, err := stableCodexPolicy(opts.Mode)
		if err != nil {
			return nil, err
		}
		launch = map[string]any{"binary": opts.Binary, "cwd": opts.CWD, "approvalPolicy": approval, "sandbox": sandbox}
		if len(opts.MCP.Stdio) != 0 {
			launch["stdioServers"] = opts.MCP.Stdio
		}
		if len(opts.MCP.HTTP) != 0 {
			if opts.MCP.ProxyToken == "" {
				return nil, errors.New("Codex HTTP integrations require a proxy credential")
			}
			launch["httpServers"] = opts.MCP.HTTP
			launch["proxyToken"] = opts.MCP.ProxyToken
		}
		if opts.PersistentCodex {
			launch["persistent"] = true
			if resume != "" {
				launch["resumeThreadId"] = resume
			}
		}
	default:
		return nil, errors.New("stable provider is not supported")
	}
	if opts.agentPrepared != nil {
		if !opts.Agent || opts.AgentLaunch == nil {
			return nil, errors.New("invalid agent launch")
		}
		launch["agent"] = map[string]any{"env": opts.agentPrepared.Env, "cliDir": opts.agentPrepared.HelperDir}
		if opts.Provider == "codex" {
			if opts.AgentLaunch.DeveloperInstructions == "" {
				return nil, errors.New("stable agent instructions are required")
			}
			launch["developerInstructions"] = opts.AgentLaunch.DeveloperInstructions
		}
	}
	if opts.Provider == "codex" && resume == "" && opts.Subagents != nil {
		hint := opts.Subagents.CodexHint()
		if existing, ok := launch["developerInstructions"].(string); ok {
			hint = existing + "\n\n" + hint
		}
		launch["developerInstructions"] = hint
	}
	return json.Marshal(launch)
}

// StableProviderSupported reports which providers the daemon can admit.
// The connected host may advertise a smaller set of adapters.
func StableProviderSupported(provider string) bool {
	return provider == "codex" || stableACPProvider(provider)
}

func genericACPProvider(provider string) bool {
	return oneOf(provider, "devin", "goose", "droid", "fx", "kimi", "antigravity", "cursor", "grok")
}

func stableACPProvider(provider string) bool {
	return genericACPProvider(provider) || oneOf(provider, "claude", "amp", "pi", "ohMyPi", "copilot", "deepSeek", "openCode", "muse")
}

// ValidateStableProviderMode checks an agent's inherited permissions before
// creating its task or checkout. Admission still checks the saved selection.
func ValidateStableProviderMode(provider, mode string) error {
	switch provider {
	case "codex":
		_, _, err := stableCodexPolicy(mode)
		return err
	case "amp", "pi", "ohMyPi":
		if mode != "fullAccess" {
			return errors.New("provider requires Full Access")
		}
		return nil
	case "fx", "antigravity", "claude", "copilot", "deepSeek", "openCode", "muse":
		if !oneOf(mode, "ask", "autoAcceptEdits", "auto", "fullAccess") {
			return errors.New("unsupported ACP access mode")
		}
		return nil
	case "droid":
		_, err := droidAccessMode(mode)
		return err
	case "devin", "goose", "kimi", "cursor", "grok":
		if mode != "ask" {
			if provider == "grok" {
				return errors.New("stable Grok requires supervised mode")
			}
			if provider == "cursor" {
				return errors.New("stable Cursor requires supervised mode")
			}
			if provider == "kimi" {
				return errors.New("stable Kimi requires supervised mode")
			}
			if provider == "goose" {
				return errors.New("stable Goose requires supervised mode")
			}
			return errors.New("stable Devin requires supervised mode")
		}
		return nil
	default:
		return errors.New("stable provider is not supported")
	}
}

// Droid maps Goddard permission choices to native autonomy levels.
func droidAccessMode(mode string) (string, error) {
	switch mode {
	case "ask":
		return "normal", nil
	case "autoAcceptEdits":
		return "auto-low", nil
	case "auto":
		return "auto-medium", nil
	case "fullAccess":
		return "auto-high", nil
	default:
		return "", errors.New("unsupported Droid access mode")
	}
}

func stableCodexPolicy(mode string) (string, string, error) {
	switch mode {
	case "ask":
		return "untrusted", "read-only", nil
	case "autoAcceptEdits":
		return "on-request", "workspace-write", nil
	case "fullAccess":
		return "never", "danger-full-access", nil
	default:
		return "", "", errors.New("stable Codex permission mode is not supported")
	}
}

func sameOptionalString(a, b *string) bool {
	return (a == nil && b == nil) || (a != nil && b != nil && *a == *b)
}

// Admit creates a provider only for an already saved, started task. The caller
// supplies a unique attempt ID, used for both runtime session and command.
// Before contacting the host it writes an existing-schema applying fence; any
// ambiguous failure leaves that fence for explicit reconciliation. The manager
// supports explicitly provisioned agent ingress and confirmed-stop retirement.
// Boss tasks require transaction-bound authorization.
func (m *StableRuntimeManager) Admit(ctx context.Context, taskID, attemptID, root, credential string, hello runtimeipc.ClientHello, opts StableAdmissionOptions, now uint64) (*ManagedStableAttachment, error) {
	if m == nil || m.live == nil || m.live.db == nil || m.controllers == nil {
		return nil, errors.New("stable runtime manager is not initialized")
	}
	id, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	attempt, err := wireuuid.Normalize(attemptID)
	if err != nil {
		return nil, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.routeLineageClosed = true
	return m.admitLocked(ctx, id, attempt, root, credential, hello, opts, now)
}

func (m *StableRuntimeManager) admitLocked(ctx context.Context, id, attempt, root, credential string, hello runtimeipc.ClientHello, opts StableAdmissionOptions, now uint64) (*ManagedStableAttachment, error) {
	var err error
	if m.attachments[id] != nil {
		return nil, errors.New("stable runtime task is already attached")
	}
	if _, _, err = m.live.BeginSessionUpdate(ctx, id); err != nil {
		return nil, err
	}
	if err = m.live.FlushSession(ctx, id); err != nil {
		return nil, err
	}
	m.live.writeMu.Lock()
	m.live.mu.Lock()
	track := m.live.updates[id]
	if track == nil || track.reserved || track.dirty || track.cold || track.missingDetail || track.ephemeral || track.baseline == nil {
		m.live.mu.Unlock()
		m.live.writeMu.Unlock()
		return nil, ErrSessionWriteConflict
	}
	track.reserved = true
	snapshot, columns, baseline := cloneSession(m.live.sessions[id]), cloneColumns(track.columns), *track.baseline
	m.live.mu.Unlock()
	locked := true
	release := func() {
		if locked {
			m.live.mu.Lock()
			track.reserved = false
			m.live.mu.Unlock()
			m.live.writeMu.Unlock()
			locked = false
		}
	}
	defer release()
	if !sessionDetailLoaded(snapshot) || (!sessionStarted(snapshot) && opts.BossAuthorize == nil && !opts.AutomationNewTask) || columns.ArchivedAt != nil {
		return nil, errors.New("stable runtime requires a saved active task")
	}
	if opts.AgentLaunch != nil {
		if !opts.Agent {
			return nil, errors.New("invalid agent launch")
		}
		prepared, err := runtimeipc.PrepareAgentIngress(root, opts.AgentLaunch.DescriptorDir, opts.AgentLaunch.HelperPath, id, opts.AgentLaunch.ParentTask, "")
		if err != nil {
			return nil, err
		}
		opts.agentPrepared = &prepared
	}
	var launch json.RawMessage
	if opts.ScopedMCP == nil {
		launch, err = stableLaunchPayload(opts, snapshot, columns)
		if err != nil {
			return nil, err
		}
	} else if opts.BossAuthorize == nil || opts.MCP.Configured() {
		return nil, errors.New("invalid managed MCP admission")
	}
	check, err := m.live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	if err = ensureNoAmbiguousStableIntents(ctx, check, id, nil); err != nil {
		_ = check.Close()
		return nil, err
	}
	prior, err := LoadStableLink(ctx, check, id)
	_ = check.Close()
	if err != nil {
		return nil, err
	}
	if prior != nil {
		return nil, errors.New("stable runtime link already exists")
	}
	if opts.Provider == "openCode" && opts.EnsureOpenCode != nil {
		if err := opts.EnsureOpenCode(ctx); err != nil {
			return nil, err
		}
	}
	owner, err := m.controllers.Get(ctx, root, credential, hello)
	if err != nil {
		return nil, err
	}
	namespace, instance := owner.Identity()
	if opts.ScopedMCP != nil {
		opts.MCP = opts.ScopedMCP.Bind(instance, attempt)
		launch, err = stableLaunchPayload(opts, snapshot, columns)
		if err != nil {
			return nil, err
		}
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		return nil, err
	}
	if opts.Provider == "goose" && opts.MCP.Configured() && !stream.SupportsCapability("goose-mcp-v1") {
		_ = stream.Close()
		return nil, errors.New("Goose integrations require a newer runtime host")
	}
	bridgeMCP := oneOf(opts.Provider, "deepSeek", "openCode")
	if bridgeMCP && opts.MCP.Configured() && !stream.SupportsCapability("bridge-mcp-stdin-v1") {
		_ = stream.Close()
		return nil, errors.New("bridge integrations require a newer runtime host")
	}
	if !bridgeMCP && opts.Provider != "codex" && opts.MCP.Configured() && !stream.SupportsCapability("acp-stdio-mcp-v1") {
		_ = stream.Close()
		return nil, errors.New("ACP stdio integrations require a newer runtime host")
	}
	if !bridgeMCP && opts.Provider != "codex" && len(opts.MCP.HTTP) > 0 && !stream.SupportsCapability("acp-http-mcp-v1") {
		_ = stream.Close()
		return nil, errors.New("ACP HTTP integrations require a newer runtime host")
	}
	if opts.Subagents != nil && opts.Provider != "codex" && !stream.SupportsCapability("subagent-choices-v1") {
		_ = stream.Close()
		return nil, errors.New("named subagents require a newer runtime host")
	}
	inventory, err := stream.Reconcile(ctx, owner.Grant().Epoch)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	if err = validateAdmissionInventory(inventory, owner.Grant().Epoch, instance, attempt); err != nil {
		_ = stream.Close()
		return nil, err
	}
	priorCommand, err := stream.Command(ctx, attempt)
	_ = stream.Close()
	if err != nil {
		return nil, err
	}
	if priorCommand != nil {
		return nil, errors.New("runtime admission identity was already used")
	}
	row := StableLink{SessionID: id, Namespace: namespace, RuntimeSessionID: attempt, RuntimeInstance: instance, Generation: 1, Status: "applying", UpdatedAt: now}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	if err = insertStableAdmissionFenceAuthorized(ctx, conn, row, &baseline, opts.BossAuthorize); err != nil {
		_ = conn.Close()
		return nil, err
	}
	requested := map[string]any{"provider": opts.Provider, "options": stableNativeOptions(opts.Provider, opts.ContextWindow)}
	if columns.Model != nil {
		requested["model"] = *nativeStableModel(opts.Provider, columns.Model, opts.ContextWindow)
	}
	if columns.ReasoningEffort != nil {
		requested["effort"] = *columns.ReasoningEffort
	}
	action, err := json.Marshal(map[string]any{"op": "admitSession", "sessionId": attempt, "adapter": opts.Provider, "launch": launch, "requested": requested})
	if err != nil {
		_ = conn.Close()
		return nil, err
	}
	if opts.ScopedMCP != nil {
		opts.ScopedMCP.Activate()
	}
	receipt, err := owner.Execute(ctx, attempt, nil, action)
	if err != nil {
		_ = conn.Close()
		return nil, errors.New("runtime admission outcome requires reconciliation")
	}
	var disposition struct {
		State   string `json:"state"`
		Outcome struct {
			Kind string `json:"kind"`
		} `json:"outcome"`
	}
	if json.Unmarshal(receipt.Disposition, &disposition) != nil {
		_ = conn.Close()
		return nil, errors.New("runtime admission outcome requires reconciliation")
	}
	if disposition.State == "rejected" {
		if err = clearStableAdmissionFence(ctx, conn, row); err != nil {
			_ = conn.Close()
			return nil, err
		}
		_ = conn.Close()
		return nil, errors.New("runtime admission was rejected")
	}
	if disposition.State != "terminal" || disposition.Outcome.Kind != "completed" {
		_ = conn.Close()
		return nil, errors.New("runtime admission outcome requires reconciliation")
	}
	var agentEvidence *runtimeipc.AgentIngressEvidence
	if opts.agentPrepared != nil {
		stream, e := owner.OpenStream(ctx)
		if e == nil {
			sref := runtimeipc.SessionRef{SessionID: attempt, Generation: 1}
			var reservations []string
			if opts.AgentLaunch.ReconcileClaims != nil {
				reservations, e = opts.AgentLaunch.ReconcileClaims(ctx, stream, owner.Grant().Epoch, root, id, sref, *opts.agentPrepared, false)
			} else {
				e = runtimeipc.ProvisionAgentIngress(ctx, stream, owner.Grant().Epoch, root, id, sref, *opts.agentPrepared, nil, false)
			}
			if e == nil {
				var evidence runtimeipc.AgentIngressEvidence
				evidence, e = runtimeipc.AgentEvidence(root, id, sref, *opts.agentPrepared)
				if e == nil && opts.AgentLaunch.ReconcileClaims != nil {
					evidence, e = runtimeipc.WithReconciledAgentReservations(evidence, reservations)
				}
				if e == nil {
					agentEvidence = &evidence
				}
			}
			_ = stream.Close()
		}
		if e != nil {
			_ = conn.Close()
			return nil, errors.New("runtime agent provisioning requires reconciliation")
		}
	}
	if err = updateStableLink(ctx, conn, row, "live", 0); err != nil {
		_ = conn.Close()
		return nil, errors.New("runtime admission link requires reconciliation")
	}
	_ = conn.Close()
	row.Status = "live"
	release()
	stream, err = owner.OpenStream(ctx)
	if err != nil {
		return nil, err
	}
	attachment, err := m.live.reattachStableRuntimeForRecovery(ctx, stream, owner.Grant().Epoch, row, false, nil, false, agentEvidence)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	if opts.agentPrepared != nil {
		attachment.agentRoot = root
		attachment.agentPrepared = opts.agentPrepared
	}
	_ = stream.Close()
	stream = owner.TaskStream()
	attachment.host = stream
	initial := cloneStableSessionOptions(opts.sessionOptions())
	handle := &ManagedStableAttachment{manager: m, taskID: id, stream: stream, attachment: attachment, owner: owner, appliedOptions: &initial, freshAdmission: true}
	m.attachments[id] = handle
	return handle, nil
}

func insertStableAdmissionFence(ctx context.Context, conn *sql.Conn, row StableLink, baseline *SessionWriteBaseline) error {
	return insertStableAdmissionFenceAuthorized(ctx, conn, row, baseline, nil)
}

func insertStableAdmissionFenceAuthorized(ctx context.Context, conn *sql.Conn, row StableLink, baseline *SessionWriteBaseline, authorize func(context.Context, *sql.Conn) error) error {
	row, err := row.normalized()
	if err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	current, err := sessionBaselineInTransaction(ctx, conn, row.SessionID)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrSessionWriteConflict
	}
	if err != nil {
		return err
	}
	if current.digest != baseline.digest {
		return ErrSessionWriteConflict
	}
	if authorize != nil {
		if err = validateBossRuntimeWrite(ctx, conn, authorize); err != nil {
			return err
		}
	}
	var owners int
	err = conn.QueryRowContext(ctx, `SELECT COUNT(*) FROM stable_runtime_links WHERE namespace=? AND runtime_instance=? AND runtime_session_id=?`, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID).Scan(&owners)
	if err != nil {
		return err
	}
	if owners != 0 {
		return errors.New("runtime admission identity already belongs to another task")
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_links(session_id,namespace,runtime_session_id,runtime_instance,generation,applied_seq,status,updated_at) VALUES(?,?,?,?,?,?,?,?)`, row.SessionID, row.Namespace, row.RuntimeSessionID, row.RuntimeInstance, int64(row.Generation), int64(row.AppliedSeq), row.Status, int64(row.UpdatedAt))
	if err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

func clearStableAdmissionFence(ctx context.Context, conn *sql.Conn, row StableLink) error {
	res, err := conn.ExecContext(ctx, `DELETE FROM stable_runtime_links WHERE session_id=? AND namespace=? AND runtime_session_id=? AND runtime_instance=? AND generation=? AND applied_seq=? AND status=?`, row.SessionID, row.Namespace, row.RuntimeSessionID, row.RuntimeInstance, int64(row.Generation), int64(row.AppliedSeq), row.Status)
	if err != nil {
		return err
	}
	count, err := res.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("runtime admission link changed")
	}
	return nil
}

func validateAdmissionInventory(raw json.RawMessage, epoch uint64, instance, attempt string) error {
	fields, err := strictFields(raw, "runtimeInstance", "epoch", "sessions")
	if err != nil {
		return errors.New("invalid runtime inventory")
	}
	actual, err := wireuuid.Normalize(jsonString(fields["runtimeInstance"]))
	var gotEpoch *uint64
	var sessions []json.RawMessage
	if err != nil || actual != instance || json.Unmarshal(fields["epoch"], &gotEpoch) != nil || gotEpoch == nil || *gotEpoch != epoch || json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return errors.New("invalid runtime inventory")
	}
	for _, rawSession := range sessions {
		entry, err := strictFields(rawSession, "session")
		if err != nil {
			return errors.New("invalid runtime inventory session")
		}
		sref, err := strictFields(entry["session"], "sessionId")
		if err != nil {
			return errors.New("invalid runtime inventory session")
		}
		session, err := wireuuid.Normalize(jsonString(sref["sessionId"]))
		if err != nil {
			return errors.New("invalid runtime inventory session")
		}
		if session == attempt {
			return errors.New("runtime admission identity already exists")
		}
	}
	return nil
}

// ACP requires arrays even when args and env are empty. Stable environment
// order gives equivalent settings the same runtime admission identity.
func (m MCPLaunch) acpStdio() ([]map[string]any, error) {
	servers := make([]map[string]any, 0, len(m.Stdio))
	for _, server := range m.Stdio {
		if server.ID == "" || server.Command == "" {
			return nil, errors.New("invalid ACP stdio server")
		}
		env := make([]map[string]string, 0, len(server.Env))
		for _, name := range slices.Sorted(maps.Keys(server.Env)) {
			env = append(env, map[string]string{"name": name, "value": server.Env[name]})
		}
		servers = append(servers, map[string]any{"name": "goddard_" + server.ID, "command": server.Command, "args": append([]string{}, server.Args...), "env": env})
	}
	return servers, nil
}

// stableResumeID validates native resume state for both admission and idle
// cleanup. Muse and Pi pass the entire saved cursor instead of a string ID.
func stableResumeID(provider string, persistentCodex bool, saved, requested json.RawMessage) (string, error) {
	var err error
	var resume string
	if provider == "muse" && (saved != nil || requested != nil) {
		cursor, ok := decodeProviderCursor(saved)
		if !ok || cursor["sessionId"] == "" || (requested != nil && !bytes.Equal(requested, saved)) {
			return "", errors.New("Muse session does not match the task")
		}
	} else if oneOf(provider, "pi", "ohMyPi") && (saved != nil || requested != nil) {
		if saved == nil || (requested != nil && !bytes.Equal(saved, requested)) {
			return "", errors.New("Pi session does not match the task")
		}
		cursor, _ := decodeProviderCursor(saved)
		path, _ := cursor["sessionFile"].(string)
		if cursor["sessionId"] == "" || !filepath.IsAbs(path) || filepath.Ext(path) != ".jsonl" {
			return "", errors.New("Pi requires a saved native session file")
		}
	} else if provider == "amp" && (saved != nil || requested != nil) {
		cursor, _, err := providerForkContext(provider, saved)
		if err != nil {
			return "", err
		}
		resume, _ = cursor["threadId"].(string)
		if !providers.ValidAmpThread(resume) || (requested != nil && !bytes.Equal(requested, saved)) {
			return "", errors.New("invalid or mismatched durable Amp thread")
		}
	} else if oneOf(provider, "claude", "copilot", "deepSeek", "openCode") && (saved != nil || requested != nil) {
		var cursor struct {
			SessionID string `json:"sessionId"`
		}
		if json.Unmarshal(saved, &cursor) != nil || (requested != nil && !bytes.Equal(requested, saved)) {
			return "", errors.New("native resume cursor does not match the task")
		}
		if provider == "openCode" {
			if !providers.ValidOpenCodeSession(cursor.SessionID) {
				return "", errors.New("invalid OpenCode session")
			}
			resume = cursor.SessionID
		} else {
			resume, err = wireuuid.Normalize(cursor.SessionID)
		}
		if err != nil || resume != cursor.SessionID {
			return "", errors.New("invalid durable native resume cursor")
		}
	} else if genericACPProvider(provider) && (saved != nil || requested != nil) {
		cursor, _, err := providerForkContext(provider, saved)
		if err != nil {
			return "", err
		}
		if cursor == nil || requested != nil && !bytes.Equal(requested, saved) {
			return "", errors.New("ACP session does not match the task")
		}
		resume, _ = cursor[nativeIDField(provider)].(string)
		if !(provider == "cursor" && resume == "") && !validACPSessionID(resume) {
			return "", errors.New("invalid ACP session identity")
		}
	} else if saved != nil || requested != nil {
		if provider != "codex" || !persistentCodex {
			return "", errors.New("the stable runtime cannot resume a legacy provider session")
		}
		var cursor struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(saved, &cursor) != nil || cursor.ThreadID == "" {
			return "", errors.New("invalid durable Codex resume cursor")
		}
		resume = cursor.ThreadID
		if requested != nil && (json.Unmarshal(requested, &cursor) != nil || cursor.ThreadID != resume) {
			return "", errors.New("runtime resume cursor does not match the task")
		}
	}
	return resume, nil
}
