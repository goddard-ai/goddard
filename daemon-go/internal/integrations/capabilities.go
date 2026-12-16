package integrations

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"sync"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

var acpProviders = []string{"cursor", "devin", "droid", "fx", "grok", "kimi"}

// Capabilities owns the persisted ACP HTTP support cache. On an invalid or
// unreadable cache Rust starts with no capabilities; it leaves the file alone.
type Capabilities struct {
	path    string
	update  sync.Mutex
	mu      sync.RWMutex
	enabled map[string]bool
}

func OpenCapabilities(path string) *Capabilities {
	result := &Capabilities{path: path, enabled: make(map[string]bool)}
	data, err := os.ReadFile(path)
	if err != nil || !utf8.Valid(data) || !wirejson.ValidSurrogates(data) {
		return result
	}
	var values []json.RawMessage
	if json.Unmarshal(data, &values) != nil || values == nil {
		return result
	}
	ids := make([]string, 0, len(values))
	for _, raw := range values {
		var id *string
		if json.Unmarshal(raw, &id) != nil || id == nil {
			return result
		}
		ids = append(ids, *id)
	}
	for _, id := range ids {
		if slices.Contains(acpProviders, id) {
			result.enabled[id] = true
		}
	}
	return result
}

func (c *Capabilities) Supports(provider string) bool {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.enabled[provider]
}

// Record updates memory first, then attempts persistence and invokes sync even
// when persistence fails, matching Rust's externally observable ordering. sync
// must not call Record; it may read Supports. Concurrent records serialize.
func (c *Capabilities) Record(provider string, supported bool, syncProvider func(string)) error {
	if !slices.Contains(acpProviders, provider) {
		return nil
	}
	c.update.Lock()
	defer c.update.Unlock()
	c.mu.Lock()
	if c.enabled[provider] == supported {
		c.mu.Unlock()
		return nil
	}
	if supported {
		c.enabled[provider] = true
	} else {
		delete(c.enabled, provider)
	}
	ids := make([]string, 0, len(c.enabled))
	for id := range c.enabled {
		ids = append(ids, id)
	}
	c.mu.Unlock()
	slices.Sort(ids)
	err := writeCapabilities(c.path, ids)
	if syncProvider != nil {
		syncProvider(provider)
	}
	return err
}

func writeCapabilities(path string, ids []string) error {
	if path == "" {
		return errors.New("capability path is unavailable")
	}
	data, err := json.MarshalIndent(ids, "", "  ")
	if err != nil {
		return err
	}
	if err = os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return fmt.Errorf("create capability directory: %w", err)
	}
	f, err := os.CreateTemp(filepath.Dir(path), ".goddard-capabilities-*")
	if err != nil {
		return fmt.Errorf("create capability cache: %w", err)
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(data); err != nil {
		_ = f.Close()
		return fmt.Errorf("write capability cache: %w", err)
	}
	if err = f.Close(); err != nil {
		return fmt.Errorf("close capability cache: %w", err)
	}
	if err = os.Rename(f.Name(), path); err != nil {
		return fmt.Errorf("replace capability cache: %w", err)
	}
	return nil
}
