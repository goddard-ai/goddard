package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

func (b *CandidateSettingsBackend) planUsage(ctx context.Context, kind string, command json.RawMessage) (json.RawMessage, error) {
	if kind == "consumeCodexResetCredit" {
		fields, err := exactObject(command, "type", "redeemRequestId")
		if err != nil {
			return nil, err
		}
		var id *string
		if json.Unmarshal(fields["redeemRequestId"], &id) != nil || id == nil || *id == "" {
			return nil, errors.New("invalid reset credit request id")
		}
		if !b.resetCreditMu.TryLock() {
			return nil, errors.New("a Codex reset credit redemption is already in flight")
		}
		defer b.resetCreditMu.Unlock()
		outcome, err := usage.ConsumeCodexResetCredit(ctx, *id)
		if err != nil {
			return nil, err
		}
		// The verdict is authoritative even when the separate refresh fails.
		plan, _ := usage.FetchCodexPlan(ctx)
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "codexResetCredit", "outcome": outcome, "usage": plan}})
	}
	fields, err := exactObject(command, "type", "provider", "binaryOverride", "cliVersion")
	if err != nil {
		return nil, err
	}
	var provider string
	if json.Unmarshal(fields["provider"], &provider) != nil {
		return nil, errors.New("invalid plan usage provider")
	}
	var version, override *string
	for name, dest := range map[string]**string{"binaryOverride": &override, "cliVersion": &version} {
		if raw, ok := fields[name]; ok && json.Unmarshal(raw, dest) != nil {
			return nil, errors.New("invalid plan usage option")
		}
	}
	var plan map[string]any
	switch provider {
	case "claude":
		plan, err = usage.FetchClaudePlan(ctx, version)
	case "openCode", "openCode2":
		plan, err = usage.FetchOpenCodePlan(ctx)
	case "codex":
		plan, err = usage.FetchCodexPlan(ctx)
	default:
		return nil, errors.New("provider has no plan usage fetcher")
	}
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "planUsage", "usage": plan}})
}
