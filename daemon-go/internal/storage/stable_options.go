package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
)

// StableSessionOptions are the client-selected settings for an attached owner.
type StableSessionOptions struct {
	Mode                                               string
	Model, ReasoningEffort, ServiceTier, ContextWindow *string
}

// ConfirmStableOptions only confirms already activated settings. Changes need
// the durable reconfiguration path; returning false does not dispatch one.
func (a *ManagedStableAttachment) ConfirmStableOptions(ctx context.Context, opts StableSessionOptions) (bool, error) {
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
	return stableConfigurationConfirmed(provider, opts, details)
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
