package storage

import (
	"bytes"
	"encoding/json"
)

// routeDecision mirrors the serialized routing decision attached to a task.
type routeDecision struct {
	Target          routeTarget `json:"target"`
	Class           *string     `json:"class,omitempty"`
	AppliedClass    *string     `json:"appliedClass,omitempty"`
	ClassConfidence *float64    `json:"classConfidence,omitempty"`
	Phased          bool        `json:"phased,omitempty"`
	Reason          string      `json:"reason"`
	Backend         *string     `json:"backend,omitempty"`
	EvalLatencyMS   *uint64     `json:"evalLatencyMs,omitempty"`
}
type routeTarget struct {
	Provider string  `json:"provider"`
	Model    *string `json:"model,omitempty"`
	Effort   *string `json:"effort,omitempty"`
}

// decodeRouteDecision returns false when Rust would reject the enclosing edit.
func decodeRouteDecision(raw json.RawMessage) (routeDecision, bool) {
	fields, err := strictFields(raw, "target", "class", "appliedClass", "classConfidence", "phased", "reason", "backend", "evalLatencyMs")
	if err != nil {
		return routeDecision{}, false
	}
	target, err := strictFields(fields["target"], "provider", "model", "effort")
	if err != nil {
		return routeDecision{}, false
	}
	fields["target"] = filteredJSON(target)
	var input struct {
		Target *struct {
			Provider *string `json:"provider"`
			Model    *string `json:"model"`
			Effort   *string `json:"effort"`
		} `json:"target"`
		Class           *string  `json:"class"`
		AppliedClass    *string  `json:"appliedClass"`
		ClassConfidence *float64 `json:"classConfidence"`
		Phased          *bool    `json:"phased"`
		Reason          *string  `json:"reason"`
		Backend         *string  `json:"backend"`
		EvalLatencyMS   *uint64  `json:"evalLatencyMs"`
	}
	if json.Unmarshal(filteredJSON(fields), &input) != nil || input.Target == nil || input.Target.Provider == nil || input.Reason == nil {
		return routeDecision{}, false
	}
	provider, ok := canonicalProvider(*input.Target.Provider)
	if !ok {
		return routeDecision{}, false
	}
	class, ok := canonicalTaskClass(input.Class)
	if !ok {
		return routeDecision{}, false
	}
	applied, ok := canonicalTaskClass(input.AppliedClass)
	if !ok {
		return routeDecision{}, false
	}
	if input.Backend != nil {
		switch *input.Backend {
		case "typeSafe", "vercelGateway", "cloudflare", "openRouter":
		default:
			return routeDecision{}, false
		}
	}
	if value, exists := fields["phased"]; exists && bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
		return routeDecision{}, false
	}
	decision := routeDecision{Target: routeTarget{Provider: provider, Model: input.Target.Model, Effort: input.Target.Effort}, Class: class, AppliedClass: applied, ClassConfidence: input.ClassConfidence, Reason: *input.Reason, Backend: input.Backend, EvalLatencyMS: input.EvalLatencyMS}
	if input.Phased != nil {
		decision.Phased = *input.Phased
	}
	return decision, true
}
func canonicalTaskClass(value *string) (*string, bool) {
	if value == nil {
		return nil, true
	}
	out := *value
	switch out {
	case "easy", "routine":
		out = "easy"
	case "medium", "general":
		out = "medium"
	case "hard", "demanding":
		out = "hard"
	default:
		return nil, false
	}
	return &out, true
}
