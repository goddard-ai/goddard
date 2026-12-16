package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

// applyTaskConfiguration mirrors the valid configuration edit stored in the
// session column. Invalid/other edits are ignored like Rust; a non-null route
// decision is rejected until its full typed compatibility rules are ported.
func applyTaskConfiguration(result map[string]any, value string) error {
	var edit struct {
		Type          string `json:"type"`
		Configuration *struct {
			Provider *string `json:"provider"`
			Options  *struct {
				Mode            *string `json:"mode"`
				Model           *string `json:"model"`
				ReasoningEffort *string `json:"reasoningEffort"`
				ServiceTier     *string `json:"serviceTier"`
				ContextWindow   *string `json:"contextWindow"`
			} `json:"options"`
		} `json:"configuration"`
		AutoRoute     *bool           `json:"auto_route"`
		RouteDecision json.RawMessage `json:"route_decision"`
	}
	if json.Unmarshal([]byte(value), &edit) != nil || edit.Type != "configuration" || edit.Configuration == nil || edit.Configuration.Provider == nil || edit.Configuration.Options == nil || edit.Configuration.Options.Mode == nil || edit.AutoRoute == nil {
		return nil
	}
	provider, ok := canonicalProvider(*edit.Configuration.Provider)
	if !ok {
		return nil
	}
	mode := *edit.Configuration.Options.Mode
	if mode == "plan" {
		mode = "ask"
	}
	switch mode {
	case "ask", "autoAcceptEdits", "auto", "fullAccess":
	default:
		return nil
	}
	if len(edit.RouteDecision) > 0 && !bytes.Equal(bytes.TrimSpace(edit.RouteDecision), []byte("null")) {
		return errors.New("route decision not yet supported by Go projection")
	}
	result["provider"] = provider
	result["runtime_mode"] = mode
	options := edit.Configuration.Options
	for key, option := range map[string]*string{"model": options.Model, "reasoning_effort": options.ReasoningEffort, "service_tier": options.ServiceTier, "context_window": options.ContextWindow} {
		if option == nil {
			delete(result, key)
		} else {
			result[key] = *option
		}
	}
	if *edit.AutoRoute {
		result["auto_route"] = true
	} else {
		delete(result, "auto_route")
	}
	return nil
}
