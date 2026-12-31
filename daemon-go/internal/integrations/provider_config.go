package integrations

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// SyncJSONProviderConfig updates only goddard_ entries at keyPath. The caller
// owns target selection and serialization with other writers. Entries may
// contain credentials; never include them or the document in error messages.
func SyncJSONProviderConfig(path string, keyPath []string, entries map[string]json.RawMessage) error {
	for name, entry := range entries {
		if !strings.HasPrefix(name, "goddard_") || !json.Valid(entry) || !wirejson.ValidSurrogates(entry) {
			return errors.New("invalid managed provider entry")
		}
	}
	raw, err := os.ReadFile(path)
	original, missing := raw, errors.Is(err, os.ErrNotExist)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("read provider config: %w", err)
	}
	if errors.Is(err, os.ErrNotExist) || len(bytes.Trim(raw, " \t\r\n\v\f")) == 0 {
		raw = []byte(`{}`)
	}
	var document map[string]json.RawMessage
	if !wirejson.ValidSurrogates(raw) || json.Unmarshal(raw, &document) != nil || document == nil {
		return errors.New("provider config is not a JSON object")
	}
	var merge func(map[string]json.RawMessage, int) (bool, error)
	merge = func(node map[string]json.RawMessage, depth int) (bool, error) {
		if depth < len(keyPath) {
			key := keyPath[depth]
			child := map[string]json.RawMessage{}
			if value, ok := node[key]; ok {
				if json.Unmarshal(value, &child) != nil || child == nil {
					return false, errors.New("provider config section is not an object")
				}
			}
			changed, err := merge(child, depth+1)
			if err != nil || !changed {
				return changed, err
			}
			value, err := json.Marshal(child)
			if err != nil {
				return false, err
			}
			node[key] = value
			return true, nil
		}
		managed := false
		for key := range node {
			if strings.HasPrefix(key, "goddard_") {
				delete(node, key)
				managed = true
			}
		}
		if len(entries) == 0 && !managed {
			return false, nil
		}
		for key, value := range entries {
			node[key] = value
		}
		return true, nil
	}
	changed, err := merge(document, 0)
	if err != nil || !changed {
		return err
	}
	encoded, err := json.MarshalIndent(document, "", "  ")
	if err != nil {
		return errors.New("invalid provider configuration")
	}
	return replaceProviderConfig(path, original, missing, encoded)
}

func replaceProviderConfig(path string, original []byte, missing bool, encoded []byte) error {
	if bytes.Equal(original, encoded) {
		return nil
	}
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return fmt.Errorf("create provider config directory: %w", err)
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".goddard-config-*")
	if err != nil {
		return fmt.Errorf("create provider config: %w", err)
	}
	tmpPath := tmp.Name()
	defer os.Remove(tmpPath)
	if _, err = tmp.Write(encoded); err != nil {
		_ = tmp.Close()
		return fmt.Errorf("write provider config: %w", err)
	}
	if err = tmp.Close(); err != nil {
		return fmt.Errorf("close provider config: %w", err)
	}
	// A provider may write its own preferences while we encode the merge.
	current, err := os.ReadFile(path)
	if (missing && !errors.Is(err, os.ErrNotExist)) || (!missing && (err != nil || !bytes.Equal(original, current))) {
		return errors.New("provider configuration changed during sync")
	}
	if err = os.Rename(tmpPath, path); err != nil {
		return fmt.Errorf("replace provider config: %w", err)
	}
	return nil
}
