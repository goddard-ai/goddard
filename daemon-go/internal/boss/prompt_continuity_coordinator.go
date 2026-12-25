package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func validateContinuityProvider(fields map[string]json.RawMessage) error {
	provider, err := continuityRequired[string](fields, "provider")
	if err != nil {
		return err
	}
	switch provider {
	case "antigravity", "amp", "claude", "codex", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "openCode2", "goose", "grok", "kimi", "muse", "ohMyPi", "pi":
		return nil
	default:
		return errors.New("invalid Boss continuity provider")
	}
}

func validateCoordinatorBinding(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	if err := validateContinuityProvider(fields); err != nil {
		return err
	}
	if _, err := continuityUUID(fields, "session"); err != nil {
		return err
	}
	if _, err := continuityRequired[uint64](fields, "generation"); err != nil {
		return err
	}
	for _, name := range []string{"identity_revision", "grants_revision", "model"} {
		if _, err := continuityRequired[string](fields, name); err != nil {
			return err
		}
	}
	scope, err := continuityRequired[string](fields, "scope")
	if err != nil || (scope != "coordinator" && scope != "planning") {
		return errors.New("invalid Boss coordinator scope")
	}
	return nil
}

func validateCoordinatorPackage(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	if err := validateCoordinatorBinding(fields["binding"]); err != nil {
		return err
	}
	if _, err := parseContinuityContent(fields["content"]); err != nil {
		return err
	}
	for _, name := range []string{"event_ids", "effect_ids", "work_ids"} {
		values, err := continuityRequired[[]json.RawMessage](fields, name)
		if err != nil {
			return err
		}
		for _, raw := range values {
			var value *string
			if json.Unmarshal(raw, &value) != nil || value == nil {
				return errors.New("invalid Boss coordinator package identity")
			}
			if name != "effect_ids" {
				if _, err := wireuuid.Normalize(*value); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

func validateContinuityCoordinatorRecords(fields map[string]json.RawMessage) error {
	leases, err := continuityArray(fields, "replacementLeases")
	if err != nil {
		return err
	}
	for _, raw := range leases {
		lease, err := continuityObject(raw)
		if err != nil {
			return err
		}
		for _, name := range []string{"id", "broker", "predecessor", "successor"} {
			if _, err := continuityUUID(lease, name); err != nil {
				return err
			}
		}
		if _, err := continuityRequired[uint64](lease, "expires_at"); err != nil {
			return err
		}
		state, err := continuityRequired[string](lease, "state")
		if err != nil || (state != "Requested" && state != "Held" && state != "Activated" && state != "Failed") {
			return errors.New("invalid Boss replacement lease state")
		}
		startup, err := continuityObject(lease["startup"])
		if err != nil {
			return err
		}
		if err := validateContinuityProvider(startup); err != nil {
			return err
		}
		for _, name := range []string{"runtime_version", "model", "configuration_revision", "instruction_revision", "package_digest"} {
			if _, err := continuityRequired[string](startup, name); err != nil {
				return err
			}
		}
		for _, name := range []string{"runtime_id", "operation_id"} {
			if _, err := continuityUUID(startup, name); err != nil {
				return err
			}
		}
		if _, err := continuityRequired[uint64](startup, "generation"); err != nil {
			return err
		}
	}
	effects, err := continuityArray(fields, "coordinatorEffects")
	if err != nil {
		return err
	}
	for _, raw := range effects {
		effect, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityRequired[string](effect, "id"); err != nil {
			return err
		}
		if err := validateCoordinatorBinding(effect["binding"]); err != nil {
			return err
		}
		if continuityPresent(effect["resolution"]) {
			if _, err := continuityRequired[string](effect, "resolution"); err != nil {
				return err
			}
		}
	}
	return nil
}
