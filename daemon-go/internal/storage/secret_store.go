package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

// SecretStore shares Rust's integration credential namespace. Its fallback is
// private to the daemon data directory; callers must never log secret values.
type SecretStore struct {
	dir      string
	keychain secretKeychain
}

type secretKeychain interface {
	read(context.Context, string) (string, bool)
	store(context.Context, string, string) error
	remove(context.Context, string)
}

func NewSecretStore(dataDir string) *SecretStore {
	return &SecretStore{dir: filepath.Join(dataDir, "secrets"), keychain: platformSecretKeychain()}
}

// NewFileOnlySecretStore confines isolated fixtures to their own data root.
// Production must use NewSecretStore so it can share the platform Keychain.
func NewFileOnlySecretStore(dataDir string) *SecretStore {
	return &SecretStore{dir: filepath.Join(dataDir, "secrets")}
}

func (s *SecretStore) path(key string) (string, error) {
	if s == nil || key == "" || !utf8.ValidString(key) || key == "." || key == ".." || strings.ContainsAny(key, "/\\\x00") {
		return "", errors.New("invalid credential key")
	}
	return filepath.Join(s.dir, key+".secret"), nil
}

func (s *SecretStore) Read(ctx context.Context, key string) (string, bool) {
	path, err := s.path(key)
	if err != nil {
		return "", false
	}
	if s.keychain != nil {
		if value, ok := s.keychain.read(ctx, key); ok {
			return value, true
		}
	}
	value, err := os.ReadFile(path)
	if err != nil || len(value) == 0 || !utf8.Valid(value) {
		return "", false
	}
	return string(value), true
}

func (s *SecretStore) Store(ctx context.Context, key, value string) error {
	path, err := s.path(key)
	if err != nil {
		return err
	}
	if s.keychain != nil && s.keychain.store(ctx, key, value) == nil {
		_ = os.Remove(path)
		return nil
	}
	if err = os.MkdirAll(s.dir, 0700); err != nil {
		return err
	}
	if err = os.Chmod(s.dir, 0700); err != nil {
		return err
	}
	file, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0600)
	if err != nil {
		return err
	}
	if err = file.Chmod(0600); err == nil {
		_, err = file.WriteString(value)
	}
	closeErr := file.Close()
	if err != nil {
		return err
	}
	return closeErr
}

func (s *SecretStore) Remove(ctx context.Context, key string) {
	path, err := s.path(key)
	if err != nil {
		return
	}
	if s.keychain != nil {
		s.keychain.remove(ctx, key)
	}
	_ = os.Remove(path)
}
