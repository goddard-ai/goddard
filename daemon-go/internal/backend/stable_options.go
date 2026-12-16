package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type stableOptionsConfirmer interface {
	ConfirmStableOptions(context.Context, context.Context, storage.StableSessionOptions, func() (string, error), func()) (bool, error)
}

func (b *StableRuntimeBackend) handleStableOptions(ctx context.Context, task, runtime string, route *stableStopRoute, raw json.RawMessage) (json.RawMessage, error) {
	released := false
	release := func() {
		if !released {
			released = true
			route.mu.Unlock()
		}
	}
	defer release()
	fields, err := exactObject(raw, "type", "options")
	if err != nil {
		return nil, err
	}
	fields, err = exactObject(fields["options"], "mode", "model", "reasoningEffort", "serviceTier", "contextWindow")
	if err != nil {
		return nil, err
	}
	var opts storage.StableSessionOptions
	var mode *string
	if json.Unmarshal(fields["mode"], &mode) != nil || mode == nil || !validRuntimeMode(*mode) {
		return nil, errors.New("invalid runtime permission mode")
	}
	opts.Mode = *mode
	if opts.Mode == "plan" {
		opts.Mode = "ask"
	}
	for name, dst := range map[string]**string{"model": &opts.Model, "reasoningEffort": &opts.ReasoningEffort, "serviceTier": &opts.ServiceTier, "contextWindow": &opts.ContextWindow} {
		if v := bytes.TrimSpace(fields[name]); len(v) > 0 && !bytes.Equal(v, []byte("null")) {
			var value string
			if json.Unmarshal(v, &value) != nil {
				return nil, errors.New("invalid runtime options")
			}
			*dst = &value
		}
	}
	owner, ok := route.owner.(stableOptionsConfirmer)
	if !ok {
		return nil, errors.New("stable runtime cannot confirm options")
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	waitCtx, cancel := context.WithCancel(ctx)
	defer cancel()
	cancellation := transport.CancellationFromContext(ctx)
	if cancellation != nil {
		if err := cancellation.BindRuntime(runtime, cancel); err != nil {
			return nil, err
		}
		if cancellation.IsCancelled() {
			cancel()
		}
	}
	confirmed, err := owner.ConfirmStableOptions(ctx, waitCtx, opts, newID, release)
	if cancellation != nil && cancellation.IsCancelled() {
		confirmed, err = false, nil
	}
	if err != nil {
		return nil, err
	}
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	if !current {
		return nil, errors.New("daemon runtime was replaced")
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "optionsApplied", "applied": confirmed}})
}
