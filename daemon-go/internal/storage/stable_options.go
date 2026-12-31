package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"math"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// StableSessionOptions are the client-selected settings for an attached owner.
type StableSessionOptions struct {
	Provider                                           string
	Mode                                               string
	Model, ReasoningEffort, ServiceTier, ContextWindow *string
}

func ParseStablePromptOptions(raw json.RawMessage) (StableSessionOptions, error) {
	var result StableSessionOptions
	configuration, ok := decodePromptConfiguration(raw)
	if !ok {
		return result, errors.New("invalid prompt configuration")
	}
	result.Provider = configuration["provider"].(string)
	options := configuration["options"].(map[string]any)
	result.Mode = options["mode"].(string)
	for name, dst := range map[string]**string{"model": &result.Model, "reasoningEffort": &result.ReasoningEffort, "serviceTier": &result.ServiceTier, "contextWindow": &result.ContextWindow} {
		if value, ok := options[name].(string); ok {
			*dst = &value
		}
	}
	return result, nil
}

// ConfirmStableOptions confirms or requests settings under the attached owner.
// Uncertain outcomes fence later commands until the original receipt is known.
func (a *ManagedStableAttachment) ConfirmStableOptions(ctx, waitCtx context.Context, opts StableSessionOptions, newID func() (string, error), beforeWait func()) (bool, error) {
	if waitCtx.Err() != nil {
		return false, nil
	}
	a.mu.Lock()
	a.optionsSequence++
	sequence := a.optionsSequence
	a.mu.Unlock()
	confirmed, err := a.beginStableOptions(ctx, opts, newID)
	if waitCtx.Err() != nil && err == nil {
		confirmed = false
	}
	var pending *stableConfigurationWait
	if errors.As(err, &pending) {
		if beforeWait != nil {
			beforeWait()
		}
		confirmed, err = a.waitStableConfiguration(waitCtx, opts, *pending)
	}
	a.mu.Lock()
	if !a.closed && a.manager != nil && a.attachment != nil {
		a.manager.mu.Lock()
		current := a.manager.attachments[a.taskID] == a
		a.manager.mu.Unlock()
		if current && a.optionsSequence == sequence {
			if confirmed && err == nil && waitCtx.Err() == nil {
				copy := cloneStableSessionOptions(opts)
				a.appliedOptions = &copy
			} else {
				a.appliedOptions = nil
			}
		}
	}
	a.mu.Unlock()
	return confirmed, err
}

func cloneStableSessionOptions(opts StableSessionOptions) StableSessionOptions {
	copyString := func(value *string) *string {
		if value == nil {
			return nil
		}
		copy := *value
		return &copy
	}
	opts.Model = copyString(opts.Model)
	opts.ReasoningEffort = copyString(opts.ReasoningEffort)
	opts.ServiceTier = copyString(opts.ServiceTier)
	opts.ContextWindow = copyString(opts.ContextWindow)
	return opts
}

func sameStableSessionOptions(a, b StableSessionOptions) bool {
	return a.Mode == b.Mode && sameOptionalString(a.Model, b.Model) &&
		sameOptionalString(a.ReasoningEffort, b.ReasoningEffort) &&
		sameOptionalString(a.ServiceTier, b.ServiceTier) && sameOptionalString(a.ContextWindow, b.ContextWindow)
}

// Keep the catalog selection in the task. Only the native configuration
// and its reconciliation records use Claude Code's long-context suffix.
func nativeStableModel(provider string, model, window *string) *string {
	if provider == "claude" && model != nil && window != nil && *window == "1m" && !strings.HasSuffix(*model, "[1m]") {
		wire := *model + "[1m]"
		return &wire
	}
	return model
}

func validStableTier(provider string, tier *string) bool {
	return tier == nil || (provider == "amp" && oneOf(*tier, "default", "fast"))
}
func fastTier(tier *string) bool { return tier != nil && *tier == "fast" }

func copilotTier(window *string) string {
	if window == nil {
		return ""
	}
	switch strings.ToLower(strings.TrimSpace(*window)) {
	case "long_context", "1m", "long":
		return "long_context"
	case "default":
		return "default"
	}
	return ""
}

func stableNativeOptions(provider string, window *string) any {
	if provider == "copilot" && window != nil {
		return map[string]string{"contextTier": copilotTier(window)}
	}
	return nil
}

type stableNativeSettings struct {
	ContextTier *string `json:"contextTier"`
}

func matchesNativeWindow(provider string, window *string, raw json.RawMessage) bool {
	if provider != "copilot" {
		return true
	}
	var cfg struct {
		Options stableNativeSettings `json:"options"`
	}
	return json.Unmarshal(raw, &cfg) == nil && cfg.Options.matches(provider, window)
}

func (s stableNativeSettings) matches(provider string, window *string) bool {
	if provider != "copilot" {
		return true
	}
	if s.ContextTier == nil {
		return window == nil
	}
	return window != nil && *s.ContextTier != "" && *s.ContextTier == copilotTier(window)
}

func ValidStableWindow(provider string, model, window *string) bool {
	if provider == "copilot" && window != nil {
		return model != nil && strings.TrimSpace(*model) != "" && copilotTier(window) != ""
	}
	return window == nil || (provider == "claude" && oneOf(*window, "200k", "1m") && (*window != "1m" || (model != nil && strings.TrimSpace(*model) != "")))
}

type stableConfigurationWait struct {
	revision  uint64
	commandID string
}

func (w *stableConfigurationWait) Error() string {
	return "runtime configuration activation is pending"
}

func (a *ManagedStableAttachment) beginStableOptions(ctx context.Context, opts StableSessionOptions, newID func() (string, error)) (bool, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil {
		return false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped {
		return false, errors.New("stable runtime attachment is stopped")
	}
	live := attachment.live
	live.mu.Lock()
	track := live.updates[a.taskID]
	provider := ""
	if track != nil {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	if provider == "" {
		return false, errors.New("stable runtime task is unavailable")
	}
	if opts.Provider != "" && opts.Provider != provider {
		return false, errors.New("prompt provider changed")
	}
	if a.appliedOptions != nil && sameStableSessionOptions(*a.appliedOptions, opts) {
		return true, nil
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	row, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return false, err
	}
	if row == nil || *row != attachment.row {
		return false, errors.New("stable runtime attachment owner changed")
	}
	conn, err = live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	err = reconcileStableConfigIntents(ctx, conn, a.stream, *row)
	_ = conn.Close()
	if err != nil {
		return false, err
	}
	if !validStableTier(provider, opts.ServiceTier) || !ValidStableWindow(provider, opts.Model, opts.ContextWindow) {
		return false, nil
	}
	if stableACPProvider(provider) && ValidateStableProviderMode(provider, opts.Mode) != nil {
		return false, nil
	}
	opts.Model = nativeStableModel(provider, opts.Model, opts.ContextWindow)
	inventory, err := a.stream.Reconcile(ctx, attachment.epoch)
	if err != nil {
		return false, err
	}
	var details stableInventoryRequests
	if err = reconcileStableInventory(inventory, attachment.epoch, attachment.row, provider, nil, nil, true, &details, attachment.agentEvidence); err != nil {
		return false, err
	}
	if err = validateStableLaunch(inventory, attachment.row, provider, opts.Mode, fastTier(opts.ServiceTier)); err != nil {
		return false, nil
	}
	conn, err = live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	if err = resolveActivatedStableConfigs(ctx, conn, *row, provider, details); err == nil {
		err = ensureNoAmbiguousStableSubmissionsExcept(ctx, conn, a.taskID, row, "")
	}
	var pendingIntent *stableConfigurationWait
	if err == nil {
		pendingIntent, err = stablePendingConfiguration(ctx, conn, *row, provider, opts)
	}
	_ = conn.Close()
	if err != nil {
		return false, err
	}
	if pendingIntent != nil {
		return false, pendingIntent
	}
	confirmed, err := stableConfigurationConfirmed(provider, opts, details)
	if err != nil || confirmed {
		return confirmed, err
	}
	revision, reset, pending, err := stableNextConfiguration(provider, opts, details)
	if err != nil || reset {
		return false, err
	}
	if pending {
		var expected uint64
		if json.Unmarshal(details.RequestedRevision, &expected) != nil || expected == 0 {
			return false, errors.New("invalid pending runtime revision")
		}
		return false, &stableConfigurationWait{revision: expected}
	}
	if newID == nil || a.owner == nil {
		return false, errors.New("runtime configuration owner is unavailable")
	}
	commandID, err := newID()
	if err != nil {
		return false, err
	}
	prior, err := a.stream.Command(ctx, commandID)
	if err != nil {
		return false, err
	}
	if prior != nil {
		return false, errors.New("runtime configuration command identity was already used")
	}
	target := map[string]any{"provider": provider, "options": stableNativeOptions(provider, opts.ContextWindow)}
	if opts.Model != nil {
		target["model"] = *opts.Model
	}
	if opts.ReasoningEffort != nil {
		target["effort"] = *opts.ReasoningEffort
	}
	var action json.RawMessage
	conn, err = live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err == nil {
		stored, e := LoadStableLink(ctx, conn, a.taskID)
		if e != nil {
			err = e
		} else if stored == nil || *stored != *row {
			err = errors.New("stable runtime attachment owner changed")
		}
		if err == nil {
			err = ensureNoAmbiguousStableIntents(ctx, conn, a.taskID, row)
		}
		if err == nil {
			var previous uint64
			previous, err = lastStableConfigRevision(ctx, conn, *row)
			if err == nil && previous >= revision {
				if previous >= math.MaxInt64 {
					err = errors.New("runtime configuration revision exhausted")
				} else {
					revision = previous + 1
				}
			}
		}
		if err == nil {
			action, err = json.Marshal(map[string]any{"op": "reconfigure", "revision": revision, "target": target})
		}
		if err == nil {
			err = insertStableConfigIntent(ctx, conn, *row, commandID, revision, action)
		}
		if err == nil {
			_, err = conn.ExecContext(ctx, "COMMIT")
		}
		if err != nil {
			_, _ = conn.ExecContext(context.Background(), "ROLLBACK")
		}
	}
	_ = conn.Close()
	if err != nil {
		return false, err
	}
	ref := &runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	receipt, err := a.owner.Execute(ctx, commandID, ref, action)
	if err != nil {
		attachment.stopped = true
		return false, errors.New("runtime configuration outcome requires reconciliation")
	}
	if receipt.CommandID != commandID {
		attachment.stopped = true
		return false, errors.New("runtime configuration receipt identity mismatch")
	}
	conn, err = live.db.Conn(ctx)
	if err != nil {
		attachment.stopped = true
		return false, err
	}
	resolved, err := recordStableConfigReceipt(ctx, conn, a.taskID, receipt)
	_ = conn.Close()
	if err != nil {
		attachment.stopped = true
		return false, errors.New("runtime configuration outcome requires reconciliation")
	}
	var disposition struct {
		State   string `json:"state"`
		Outcome struct {
			Kind string `json:"kind"`
		} `json:"outcome"`
	}
	if json.Unmarshal(receipt.Disposition, &disposition) != nil {
		return false, errors.New("invalid runtime configuration receipt")
	}
	if disposition.State == "providerAccepted" || (disposition.State == "terminal" && disposition.Outcome.Kind == "completed") {
		return true, nil
	}
	if !resolved {
		if disposition.State == "uncertain" {
			return false, &stableConfigurationWait{revision: revision, commandID: commandID}
		}
		attachment.stopped = true
		return false, errors.New("runtime configuration outcome requires reconciliation")
	}
	return disposition.State == "providerAccepted" || (disposition.State == "terminal" && disposition.Outcome.Kind == "completed"), nil
}

func stableNextConfiguration(provider string, opts StableSessionOptions, details stableInventoryRequests) (uint64, bool, bool, error) {
	var requested struct {
		Provider *string `json:"provider"`
		Model    *string `json:"model"`
		Effort   *string `json:"effort"`
	}
	if len(details.Requested) != 0 && (bytes.Equal(bytes.TrimSpace(details.Requested), []byte("null")) || json.Unmarshal(details.Requested, &requested) != nil) {
		return 0, false, false, errors.New("invalid requested runtime configuration")
	}
	if (requested.Model != nil && opts.Model == nil) || (requested.Effort != nil && opts.ReasoningEffort == nil) {
		return 0, true, false, nil
	}
	var requestedRevision uint64
	if len(details.RequestedRevision) != 0 {
		var r *uint64
		if json.Unmarshal(details.RequestedRevision, &r) != nil || r == nil {
			return 0, false, false, errors.New("invalid requested runtime revision")
		}
		requestedRevision = *r
	}
	effectiveRevision := uint64(0)
	if len(bytes.TrimSpace(details.Effective)) != 0 && !bytes.Equal(bytes.TrimSpace(details.Effective), []byte("null")) {
		fields, err := strictFields(details.Effective, "revision")
		var r *uint64
		if err != nil || json.Unmarshal(fields["revision"], &r) != nil || r == nil {
			return 0, false, false, errors.New("invalid effective runtime revision")
		}
		effectiveRevision = *r
	}
	if stableACPProvider(provider) && matchesNativeWindow(provider, opts.ContextWindow, details.Requested) && requestedRevision > effectiveRevision && requested.Provider != nil && *requested.Provider == provider && (opts.Model == nil || (requested.Model != nil && *requested.Model == *opts.Model)) && (opts.ReasoningEffort == nil || (requested.Effort != nil && *requested.Effort == *opts.ReasoningEffort)) {
		return 0, false, true, nil
	}
	if effectiveRevision > requestedRevision {
		requestedRevision = effectiveRevision
	}
	if requestedRevision >= math.MaxInt64 {
		return 0, false, false, errors.New("runtime configuration revision exhausted")
	}
	return requestedRevision + 1, false, false, nil
}

func stableConfigurationConfirmed(provider string, opts StableSessionOptions, details stableInventoryRequests) (bool, error) {
	var requested struct {
		Model  *string `json:"model"`
		Effort *string `json:"effort"`
	}
	if len(details.Requested) != 0 && (bytes.Equal(bytes.TrimSpace(details.Requested), []byte("null")) || json.Unmarshal(details.Requested, &requested) != nil) {
		return false, errors.New("invalid requested runtime configuration")
	}
	if (requested.Model != nil && opts.Model == nil) || (requested.Effort != nil && opts.ReasoningEffort == nil) {
		return false, nil
	}
	var requestedRevision uint64
	if len(details.RequestedRevision) != 0 {
		var revision *uint64
		if json.Unmarshal(details.RequestedRevision, &revision) != nil || revision == nil {
			return false, errors.New("invalid requested runtime revision")
		}
		requestedRevision = *revision
	}
	if len(bytes.TrimSpace(details.Effective)) == 0 || bytes.Equal(bytes.TrimSpace(details.Effective), []byte("null")) {
		return false, nil
	}
	fields, err := strictFields(details.Effective, "revision", "config")
	if err != nil {
		return false, errors.New("invalid effective runtime configuration")
	}
	var revision *uint64
	if json.Unmarshal(fields["revision"], &revision) != nil || revision == nil {
		return false, errors.New("invalid effective runtime revision")
	}
	actualProvider, model, effort, _, err := stableEffectiveConfig(fields["config"])
	if err != nil {
		return false, err
	}
	if !matchesNativeWindow(provider, opts.ContextWindow, fields["config"]) || *revision < requestedRevision || actualProvider == nil || *actualProvider != provider {
		return false, nil
	}
	if opts.Model != nil && (model == nil || *model != *opts.Model) {
		return false, nil
	}
	if opts.ReasoningEffort != nil && (effort == nil || *effort != *opts.ReasoningEffort) {
		return false, nil
	}
	return true, nil
}

// Wait outside the route and attachment gates so replay and Stop can proceed.
// Each probe rechecks local and durable ownership before trusting host truth.
func (a *ManagedStableAttachment) waitStableConfiguration(ctx context.Context, opts StableSessionOptions, wait stableConfigurationWait) (bool, error) {
	waitCtx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	ticker := time.NewTicker(50 * time.Millisecond)
	defer ticker.Stop()
	for {
		reached, matches, err := a.checkStableActivation(waitCtx, opts, wait)
		if waitCtx.Err() != nil {
			return false, nil
		}
		if err != nil {
			return false, err
		}
		if reached {
			return matches, nil
		}
		select {
		case <-waitCtx.Done():
			return false, nil
		case <-ticker.C:
		}
	}
}

func (a *ManagedStableAttachment) checkStableActivation(ctx context.Context, opts StableSessionOptions, wait stableConfigurationWait) (bool, bool, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil {
		return false, false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return false, false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped {
		return false, false, errors.New("stable runtime attachment is stopped")
	}
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return false, false, err
	}
	defer conn.Close()
	row, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return false, false, err
	}
	if row == nil || *row != attachment.row {
		return false, false, errors.New("stable runtime attachment owner changed")
	}
	live.mu.Lock()
	track := live.updates[a.taskID]
	provider := ""
	if track != nil {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	if provider == "" {
		return false, false, errors.New("stable runtime task is unavailable")
	}
	opts.Model = nativeStableModel(provider, opts.Model, opts.ContextWindow)
	inventory, err := a.stream.Reconcile(ctx, attachment.epoch)
	if err != nil {
		return false, false, err
	}
	var details stableInventoryRequests
	if err = reconcileStableInventory(inventory, attachment.epoch, *row, provider, nil, nil, true, &details, attachment.agentEvidence); err != nil {
		return false, false, err
	}
	if err = validateStableLaunch(inventory, *row, provider, opts.Mode, fastTier(opts.ServiceTier)); err != nil {
		return false, false, err
	}
	reached, matches, err := stableEffectiveActivation(provider, opts, details.Effective, wait.revision)
	if err != nil || !reached {
		return reached, false, err
	}
	if matches && wait.commandID != "" {
		var verified bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_config_intents WHERE task_id=? AND command_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND revision=? AND resolved=1 AND activation_verified=1)`, row.SessionID, wait.commandID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, wait.revision).Scan(&verified); err != nil {
			return false, false, err
		}
		if verified {
			return true, true, nil
		}
		receipt, err := a.stream.Command(ctx, wait.commandID)
		if err != nil {
			return false, false, err
		}
		if receipt == nil {
			return false, false, nil
		}
		if _, err = recordStableConfigReceipt(ctx, conn, row.SessionID, *receipt); err != nil {
			return false, false, err
		}
		intents, err := listUnresolvedStableConfigs(ctx, conn, row.SessionID)
		if err != nil {
			return false, false, err
		}
		applied := false
		for _, intent := range intents {
			if intent.CommandID == wait.commandID && intent.Revision == wait.revision && stableConfigReceiptApplied(intent, *row) {
				applied = true
			}
		}
		if !applied {
			return false, false, nil
		}
		if err = resolveStableConfigActivation(ctx, conn, *row, wait.commandID, wait.revision, provider, opts); err != nil {
			return false, false, err
		}
	}
	return true, matches, nil
}

func stableEffectiveActivation(provider string, opts StableSessionOptions, raw json.RawMessage, expected uint64) (bool, bool, error) {
	if len(bytes.TrimSpace(raw)) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return false, false, nil
	}
	fields, err := strictFields(raw, "revision", "config")
	var revision *uint64
	if err != nil || json.Unmarshal(fields["revision"], &revision) != nil || revision == nil {
		return false, false, errors.New("invalid effective runtime revision")
	}
	if *revision < expected {
		return false, false, nil
	}
	actual, model, effort, _, err := stableEffectiveConfig(fields["config"])
	if err != nil {
		return false, false, err
	}
	return true, matchesNativeWindow(provider, opts.ContextWindow, fields["config"]) && actual != nil && *actual == provider && (opts.Model == nil || (model != nil && *model == *opts.Model)) && (opts.ReasoningEffort == nil || (effort != nil && *effort == *opts.ReasoningEffort)), nil
}
