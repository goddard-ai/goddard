package storage

import (
	"bytes"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
)

// ErrSettingsUnsupported marks valid data the current codec cannot yet handle.
// It must never be treated as corruption or trigger a destructive fallback.
var ErrSettingsUnsupported = errors.New("settings contain unsupported data")

// SettingsCodec validates and normalizes a daemon settings document. Decode
// must be deterministic and side-effect free. changed requests a rewrite on
// open; startup-only migrations belong in SettingsStartupMigrator.
type SettingsCodec interface {
	Decode([]byte) (normalized []byte, changed bool, err error)
}

// SettingsStartupMigrator applies migrations that Rust runs at open only.
// In particular, replacing settings must not disable a rule the user enables.
type SettingsStartupMigrator interface {
	MigrateOnOpen([]byte) (normalized []byte, changed bool, err error)
}

// SettingsStore keeps reads on the last successfully persisted snapshot.
// The codec owns Rust-compatible defaults, field validation and normalization;
// callers must absorb write-only credentials before calling Replace.
type SettingsStore struct {
	path     string
	codec    SettingsCodec
	writer   sync.Mutex
	mu       sync.RWMutex
	snapshot []byte
}

// OpenSettingsStore imports the first valid legacy document only when the
// current file is absent. Corrupt current data is preserved under a unique
// quarantine name. Defaults are supplied by the full settings codec owner.
func OpenSettingsStore(path string, legacy []string, defaults []byte, codec SettingsCodec) (*SettingsStore, error) {
	if codec == nil {
		return nil, errors.New("settings store is not initialized")
	}
	return openSettingsStore(path, legacy, defaults, codec, codec.Decode, nil)
}

func openSettingsStore(path string, legacy []string, defaults []byte, codec SettingsCodec, decode func([]byte) ([]byte, bool, error), prepare func([]byte) ([]byte, bool, error)) (*SettingsStore, error) {
	if path == "" || codec == nil || decode == nil {
		return nil, errors.New("settings store is not initialized")
	}
	normalized, changed, err := decode(defaults)
	if err != nil || !validSettingsObject(normalized) {
		return nil, errors.New("invalid default settings")
	}
	write := changed
	raw, err := os.ReadFile(path)
	switch {
	case err == nil:
		candidate, rewrite, decodeErr := decode(raw)
		if errors.Is(decodeErr, ErrSettingsUnsupported) {
			return nil, ErrSettingsUnsupported
		}
		if decodeErr != nil || !validSettingsObject(candidate) {
			if err = quarantineSettings(path); err != nil {
				return nil, err
			}
			write = true
		} else {
			normalized, write = candidate, rewrite
		}
	case errors.Is(err, os.ErrNotExist):
		for _, old := range legacy {
			if old == path {
				continue
			}
			raw, readErr := os.ReadFile(old)
			if errors.Is(readErr, os.ErrNotExist) {
				continue
			}
			if readErr != nil {
				return nil, readErr
			}
			candidate, _, decodeErr := decode(raw)
			if errors.Is(decodeErr, ErrSettingsUnsupported) {
				return nil, ErrSettingsUnsupported
			}
			if decodeErr == nil && validSettingsObject(candidate) {
				normalized, write = candidate, true
				break
			}
		}
	default:
		return nil, err
	}
	if prepare != nil {
		prepared, preparedChanged, prepareErr := prepare(normalized)
		if prepareErr != nil {
			return nil, prepareErr
		}
		if !validSettingsObject(prepared) {
			return nil, errors.New("invalid prepared settings")
		}
		normalized = prepared
		write = write || preparedChanged
	}
	if migrator, ok := codec.(SettingsStartupMigrator); ok {
		migrated, migrationChanged, migrationErr := migrator.MigrateOnOpen(normalized)
		if migrationErr != nil || !validSettingsObject(migrated) {
			return nil, errors.New("invalid settings migration")
		}
		normalized = migrated
		write = write || migrationChanged
	}
	if write {
		if err = writeSettingsAtomic(path, normalized); err != nil {
			return nil, err
		}
	}
	return &SettingsStore{path: path, codec: codec, snapshot: append([]byte(nil), normalized...)}, nil
}

func (s *SettingsStore) Get() []byte {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return append([]byte(nil), s.snapshot...)
}

func (s *SettingsStore) Replace(raw []byte) error {
	if s == nil || s.codec == nil {
		return errors.New("settings store is not initialized")
	}
	s.writer.Lock()
	defer s.writer.Unlock()
	candidate, _, err := s.codec.Decode(raw)
	if errors.Is(err, ErrSettingsUnsupported) {
		return ErrSettingsUnsupported
	}
	if err != nil {
		return errors.New("invalid settings document")
	}
	if !validSettingsObject(candidate) {
		return errors.New("invalid settings document")
	}
	if err = writeSettingsAtomic(s.path, candidate); err != nil {
		return err
	}
	s.mu.Lock()
	s.snapshot = append([]byte(nil), candidate...)
	s.mu.Unlock()
	return nil
}

func validSettingsObject(raw []byte) bool {
	raw = bytes.TrimSpace(raw)
	return len(raw) > 0 && raw[0] == '{' && json.Valid(raw)
}

func settingsExtension(path, ext string) string {
	return strings.TrimSuffix(path, filepath.Ext(path)) + ext
}

func quarantineSettings(path string) error {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return err
	}
	return os.Rename(path, settingsExtension(path, ".json.corrupt-"+hex.EncodeToString(id[:])))
}

func writeSettingsAtomic(path string, raw []byte) error {
	var pretty bytes.Buffer
	if err := json.Indent(&pretty, raw, "", "  "); err != nil {
		return errors.New("invalid settings document")
	}
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return err
	}
	temp := settingsExtension(path, ".json.tmp")
	file, err := os.OpenFile(temp, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0600)
	if err != nil {
		return err
	}
	if err = file.Chmod(0600); err == nil {
		_, err = file.Write(pretty.Bytes())
	}
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Rename(temp, path)
}

// SavePairedClientDocument writes Rust-compatible pairing credentials with
// owner-only permissions. The pairing service serializes store mutations.
func SavePairedClientDocument(path string, document []byte) error {
	return writeSettingsAtomic(path, document)
}
