package providers

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// CacheID is the filename component used by the Rust daemon, which differs
// from the serialized provider name for some providers.
func CacheID(provider string) (string, bool) {
	switch provider {
	case "antigravity", "amp", "claude", "codex", "copilot", "cursor", "devin", "droid", "fx", "goose", "grok", "kimi", "muse", "pi":
		return provider, true
	case "deepSeek":
		return "deepseek", true
	case "openCode", "openCode2":
		return "opencode", true
	case "ohMyPi":
		return "ohmypi", true
	default:
		return "", false
	}
}

func supportsModelDiscovery(provider string) bool {
	_, ok := CacheID(provider)
	return ok && provider != "amp" && provider != "goose"
}

// CachedModels reads a nonempty Rust-compatible catalog. Missing, empty and
// malformed files are cache misses, as in Rust. The caller supplies the same
// cache directory as its Rust deployment (or an isolated fixture directory).
func CachedModels(dir, provider string) ([]Model, bool) {
	id, valid := CacheID(provider)
	if !valid || !supportsModelDiscovery(provider) {
		return nil, false
	}
	data, err := os.ReadFile(filepath.Join(dir, id+".json"))
	if err != nil || !utf8.Valid(data) || !json.Valid(data) || !wirejson.ValidSurrogates(data) {
		return nil, false
	}
	var entries []json.RawMessage
	if json.Unmarshal(data, &entries) != nil || len(entries) == 0 {
		return nil, false
	}
	models := make([]Model, 0, len(entries))
	for _, entry := range entries {
		model, err := decodeModel(entry)
		if err != nil {
			return nil, false
		}
		models = append(models, model)
	}
	return models, true
}

// WriteCachedModels publishes the whole discovered catalog with the same
// write-then-rename convention as Rust. The discovery owner serializes writes.
func WriteCachedModels(dir, provider string, models []Model) error {
	id, valid := CacheID(provider)
	if !valid {
		return errors.New("unknown provider")
	}
	if models == nil {
		models = []Model{}
	}
	data, err := json.Marshal(models)
	if err != nil {
		return err
	}
	if err = os.MkdirAll(dir, 0755); err != nil {
		return err
	}
	path := filepath.Join(dir, id+".json")
	if err = os.WriteFile(path+".tmp", data, 0666); err != nil {
		return err
	}
	return os.Rename(path+".tmp", path)
}

// serde rejects duplicate known fields but ignores unknown ones. Decoding
// through a map directly would lose that distinction.
func objectFields(data []byte, names ...string) (map[string]json.RawMessage, error) {
	// Serde also accepts structs represented as ordered sequences. Its field
	// defaults apply when the sequence ends early, but extra elements fail.
	if bytes.HasPrefix(bytes.TrimSpace(data), []byte("[")) {
		var values []json.RawMessage
		if err := json.Unmarshal(data, &values); err != nil || len(values) > len(names) {
			return nil, errors.New("invalid struct sequence")
		}
		fields := make(map[string]json.RawMessage, len(values))
		for i, value := range values {
			fields[names[i]] = value
		}
		return fields, nil
	}
	known := make(map[string]bool, len(names))
	for _, name := range names {
		known[name] = true
	}
	d := json.NewDecoder(bytes.NewReader(data))
	tok, err := d.Token()
	if err != nil || tok != json.Delim('{') {
		return nil, errors.New("expected object")
	}
	fields := make(map[string]json.RawMessage)
	for d.More() {
		tok, err = d.Token()
		if err != nil {
			return nil, err
		}
		key, ok := tok.(string)
		if !ok {
			return nil, errors.New("expected key")
		}
		var value json.RawMessage
		if err = d.Decode(&value); err != nil {
			return nil, err
		}
		if known[key] {
			if _, exists := fields[key]; exists {
				return nil, errors.New("duplicate field")
			}
			fields[key] = value
		}
	}
	if _, err = d.Token(); err != nil {
		return nil, err
	}
	if _, err = d.Token(); err != io.EOF {
		return nil, errors.New("trailing value")
	}
	return fields, nil
}

func nullValue(v json.RawMessage) bool { return bytes.Equal(bytes.TrimSpace(v), []byte("null")) }

func requiredString(fields map[string]json.RawMessage, name string) (string, error) {
	raw, ok := fields[name]
	if !ok || nullValue(raw) {
		return "", errors.New("missing string")
	}
	var value string
	if err := json.Unmarshal(raw, &value); err != nil {
		return "", err
	}
	return value, nil
}

func optionalString(fields map[string]json.RawMessage, name string) (*string, error) {
	raw, ok := fields[name]
	if !ok || nullValue(raw) {
		return nil, nil
	}
	value, err := requiredString(fields, name)
	return &value, err
}

func optionalTranslation(fields map[string]json.RawMessage, name string) (*Translation, error) {
	raw, ok := fields[name]
	if !ok || nullValue(raw) {
		return nil, nil
	}
	f, err := objectFields(raw, "key", "args")
	if err != nil {
		return nil, err
	}
	key, err := requiredString(f, "key")
	if err != nil {
		return nil, err
	}
	var args map[string]string
	if a, ok := f["args"]; ok {
		if nullValue(a) {
			return nil, errors.New("invalid translation args")
		}
		var values map[string]json.RawMessage
		if err = json.Unmarshal(a, &values); err != nil || values == nil {
			return nil, errors.New("invalid translation args")
		}
		args = make(map[string]string, len(values))
		for k := range values {
			value, err := requiredString(values, k)
			if err != nil {
				return nil, err
			}
			args[k] = value
		}
	}
	return &Translation{Key: key, Args: args}, nil
}

func decodeOption(data json.RawMessage) (ModelOption, error) {
	var result ModelOption
	f, err := objectFields(data, "id", "label", "label_i18n", "description", "description_i18n")
	if err != nil {
		return result, err
	}
	if result.ID, err = requiredString(f, "id"); err != nil {
		return result, err
	}
	if result.Label, err = requiredString(f, "label"); err != nil {
		return result, err
	}
	if result.LabelI18n, err = optionalTranslation(f, "label_i18n"); err != nil {
		return result, err
	}
	if result.Description, err = optionalString(f, "description"); err != nil {
		return result, err
	}
	result.DescriptionI18n, err = optionalTranslation(f, "description_i18n")
	return result, err
}

func optionList(fields map[string]json.RawMessage, name string) ([]ModelOption, error) {
	raw, ok := fields[name]
	if !ok {
		return []ModelOption{}, nil
	}
	if nullValue(raw) {
		return nil, errors.New("invalid option list")
	}
	var values []json.RawMessage
	if err := json.Unmarshal(raw, &values); err != nil || values == nil {
		return nil, errors.New("invalid option list")
	}
	result := make([]ModelOption, 0, len(values))
	for _, value := range values {
		option, err := decodeOption(value)
		if err != nil {
			return nil, err
		}
		result = append(result, option)
	}
	return result, nil
}

func decodeModel(data json.RawMessage) (Model, error) {
	var result Model
	f, err := objectFields(data, "id", "name", "name_i18n", "sub_provider", "is_default", "reasoning_efforts", "default_reasoning_effort", "service_tiers", "default_service_tier", "context_windows", "default_context_window")
	if err != nil {
		return result, err
	}
	if result.ID, err = requiredString(f, "id"); err != nil {
		return result, err
	}
	if result.Name, err = requiredString(f, "name"); err != nil {
		return result, err
	}
	if result.NameI18n, err = optionalTranslation(f, "name_i18n"); err != nil {
		return result, err
	}
	if result.SubProvider, err = optionalString(f, "sub_provider"); err != nil {
		return result, err
	}
	if raw, ok := f["is_default"]; ok {
		if nullValue(raw) || json.Unmarshal(raw, &result.IsDefault) != nil {
			return result, errors.New("invalid default flag")
		}
	}
	if result.ReasoningEfforts, err = optionList(f, "reasoning_efforts"); err != nil {
		return result, err
	}
	if result.DefaultReasoningEffort, err = optionalString(f, "default_reasoning_effort"); err != nil {
		return result, err
	}
	if result.ServiceTiers, err = optionList(f, "service_tiers"); err != nil {
		return result, err
	}
	if result.DefaultServiceTier, err = optionalString(f, "default_service_tier"); err != nil {
		return result, err
	}
	if result.ContextWindows, err = optionList(f, "context_windows"); err != nil {
		return result, err
	}
	result.DefaultContextWindow, err = optionalString(f, "default_context_window")
	return result, err
}

// SelectCachedModels uses cached discovery only for providers that support it.
func SelectCachedModels(dir, provider string, fallback []Model) []Model {
	if dir != "" {
		if models, ok := CachedModels(dir, provider); ok {
			return models
		}
	}
	return fallback
}
