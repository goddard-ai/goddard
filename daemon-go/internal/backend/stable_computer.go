package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type computerUseSettings struct {
	Enabled    bool `json:"computer_use_enabled"`
	Experiment bool `json:"computer_use_experiment_enabled"`
}

func (b *CandidateSettingsBackend) computerSettings() (computerUseSettings, []byte, error) {
	var cfg computerUseSettings
	if b.Read == nil {
		return cfg, nil, errors.New("computer use settings unavailable")
	}
	raw, err := b.Read()
	if err == nil {
		err = json.Unmarshal(raw, &cfg)
	}
	return cfg, raw, err
}

func (b *CandidateSettingsBackend) ComputerUseExperiment() (bool, error) {
	cfg, _, err := b.computerSettings()
	return cfg.Experiment, err
}

// StableLink has no browser service. Match the Rust daemon's ordered
// availability checks without starting an unscoped browser or running JS.
func (b *CandidateSettingsBackend) stableComputerUse(ctx context.Context, request transport.Request, agent, kind string) (json.RawMessage, error) {
	fields, err := exactObject(request.Command, "type", "code", "title", "timeoutMs", "request")
	if err != nil {
		return nil, err
	}
	if agent != "" {
		if agent != request.SessionID {
			return nil, errors.New("computer use cannot target another task")
		}
		if b.ComputerUsePrincipal == nil {
			return nil, errors.New("computer use authority unavailable")
		}
		principal, err := b.ComputerUsePrincipal(ctx, agent)
		if err != nil {
			return nil, err
		}
		if principal {
			return nil, errors.New("the boss delegates computer use to granted employees")
		}
	}
	cfg, raw, err := b.computerSettings()
	if err != nil {
		return nil, err
	}
	if kind == "agentComputerUseRun" {
		if !validComputerRun(fields["request"]) {
			return nil, errors.New("invalid computer use request")
		}
		reason := "computer_use_unavailable_for_task"
		if !cfg.Enabled || !cfg.Experiment {
			reason = "computer_use_disabled"
		} else if _, err := b.resolveEvalConfig(ctx, raw, nil); err != nil {
			reason = "jev_not_configured"
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentComputerUseResult", "result": map[string]any{"status": "unavailable", "reason": reason, "actions": []any{}}}})
	}
	if kind == "agentComputerUse" {
		var code, title *string
		var timeout *uint64
		if json.Unmarshal(fields["code"], &code) != nil || code == nil || fields["title"] != nil && json.Unmarshal(fields["title"], &title) != nil || fields["timeoutMs"] != nil && json.Unmarshal(fields["timeoutMs"], &timeout) != nil {
			return nil, errors.New("invalid computer use command")
		}
	}
	if !cfg.Enabled || !cfg.Experiment {
		return nil, errors.New("computer use is disabled")
	}
	return nil, errors.New("computer use is unavailable for this task")
}

func validComputerRun(raw json.RawMessage) bool {
	fields, ok := computerFields(raw, "url", "goal", "values", "verify", "maxActions", "timeoutMs")
	if !ok {
		return false
	}
	var url, goal *string
	var actions *uint8
	var timeout *uint64
	if json.Unmarshal(fields["url"], &url) != nil || url == nil || json.Unmarshal(fields["goal"], &goal) != nil || goal == nil {
		return false
	}
	if v := fields["maxActions"]; v != nil && json.Unmarshal(v, &actions) != nil {
		return false
	}
	if v := fields["timeoutMs"]; v != nil && json.Unmarshal(v, &timeout) != nil {
		return false
	}
	if !computerStrings(fields["values"]) {
		return false
	}
	if verify := fields["verify"]; verify != nil && !bytes.Equal(verify, []byte("null")) {
		v, ok := computerFields(verify, "urlContains", "textContains", "fields")
		if !ok || !computerStrings(v["fields"]) {
			return false
		}
		if value := v["urlContains"]; value != nil && json.Unmarshal(value, &url) != nil {
			return false
		}
		if text := v["textContains"]; text != nil {
			var pieces []*string
			if json.Unmarshal(text, &pieces) != nil || pieces == nil {
				return false
			}
			for _, piece := range pieces {
				if piece == nil {
					return false
				}
			}
		}
	}
	return true
}

// Rust denies unknown fields in the nested request and verification objects.
func computerFields(raw json.RawMessage, names ...string) (map[string]json.RawMessage, bool) {
	fields, err := exactObject(raw, names...)
	var all map[string]json.RawMessage
	return fields, err == nil && json.Unmarshal(raw, &all) == nil && len(all) == len(fields)
}

func computerStrings(raw json.RawMessage) bool {
	if raw == nil {
		return true
	}
	var values map[string]*string
	if json.Unmarshal(raw, &values) != nil || values == nil {
		return false
	}
	for _, v := range values {
		if v == nil {
			return false
		}
	}
	return true
}
