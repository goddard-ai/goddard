package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

// stableEffectiveConfig decodes only the public fields used by the daemon.
// Unknown adapter options stay opaque, except the Codex thread identity.
func stableEffectiveConfig(raw json.RawMessage) (provider, model, effort, thread *string, err error) {
	fields, e := strictFields(raw, "provider", "model", "effort", "options")
	if e != nil {
		err = errors.New("invalid runtime effective configuration")
		return
	}
	for name, dest := range map[string]**string{"provider": &provider, "model": &model, "effort": &effort} {
		if v, ok := fields[name]; ok && !bytes.Equal(bytes.TrimSpace(v), []byte("null")) {
			var value string
			if json.Unmarshal(v, &value) != nil {
				err = errors.New("invalid runtime effective configuration")
				return
			}
			*dest = &value
		}
	}
	var options map[string]json.RawMessage
	if json.Unmarshal(fields["options"], &options) == nil && options != nil {
		if value := bytes.TrimSpace(options["codexThreadId"]); len(value) > 0 && !bytes.Equal(value, []byte("null")) {
			var id string
			if json.Unmarshal(value, &id) == nil {
				thread = &id
			}
		}
	}
	return
}

func stableInventoryCodexThread(raw json.RawMessage) (*string, error) {
	if len(bytes.TrimSpace(raw)) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, nil
	}
	effective, err := strictFields(raw, "config")
	if err != nil {
		return nil, errors.New("invalid runtime effective configuration")
	}
	_, _, _, thread, err := stableEffectiveConfig(effective["config"])
	return thread, err
}

func stablePersistentCodex(raw json.RawMessage) bool {
	var effective struct {
		Options struct {
			Persistent bool `json:"codexPersistent"`
		}
	}
	return json.Unmarshal(raw, &effective) == nil && effective.Options.Persistent
}
