package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// StableSessionOptions are the client-selected settings for an attached owner.
type StableSessionOptions struct {
	Mode                                               string
	Model, ReasoningEffort, ServiceTier, ContextWindow *string
}

// ConfirmStableOptions confirms or requests settings under the attached owner.
// Uncertain outcomes fence later commands until the original receipt is known.
func (a *ManagedStableAttachment) ConfirmStableOptions(ctx context.Context, opts StableSessionOptions, newID func() (string, error)) (bool, error) {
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
	if err = reconcileStableConfigIntents(ctx, conn, a.stream, *row); err == nil {
		err = ensureNoAmbiguousStableIntents(ctx, conn, a.taskID, row)
	}
	_ = conn.Close()
	if err != nil {
		return false, err
	}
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
	if opts.ServiceTier != nil || opts.ContextWindow != nil {
		return false, nil
	}
	if provider == "devin" && opts.Mode != "ask" {
		return false, nil
	}
	inventory, err := a.stream.Reconcile(ctx, attachment.epoch)
	if err != nil {
		return false, err
	}
	var details stableInventoryRequests
	if err = reconcileStableInventory(inventory, attachment.epoch, attachment.row, provider, nil, nil, true, &details); err != nil {
		return false, err
	}
	if err = validateStableLaunch(inventory, attachment.row, provider, opts.Mode); err != nil {
		return false, nil
	}
	confirmed, err := stableConfigurationConfirmed(provider, opts, details)
	if err != nil || confirmed {
		return confirmed, err
	}
	revision, reset, pending, err := stableNextConfiguration(provider, opts, details)
	if err != nil || reset || pending {
		return false, err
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
	target := map[string]any{"provider": provider, "options": nil}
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
	if err != nil || !resolved {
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
	if provider == "devin" && requestedRevision > effectiveRevision && requested.Provider != nil && *requested.Provider == provider && (opts.Model == nil || (requested.Model != nil && *requested.Model == *opts.Model)) && (opts.ReasoningEffort == nil || (requested.Effort != nil && *requested.Effort == *opts.ReasoningEffort)) {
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
	if *revision < requestedRevision || actualProvider == nil || *actualProvider != provider {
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
