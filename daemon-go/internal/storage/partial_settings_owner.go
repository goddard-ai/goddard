package storage

import (
	"context"
	"errors"
	"sync"
)

// PartialSettingsOwner coordinates the currently ported settings subset. It is
// not a production daemon service: unsupported sections remain fenced.
type PartialSettingsOwner struct {
	mu      sync.Mutex
	store   *SettingsStore
	codec   PartialDaemonSettingsCodec
	secrets InferenceCredentialStore
	failed  func(string)
}

// OpenPartialSettingsOwner validates a selected document before touching any
// credentials, absorbs staged keys, and publishes only a sanitized snapshot.
func OpenPartialSettingsOwner(ctx context.Context, path string, legacy []string, codec PartialDaemonSettingsCodec, secrets InferenceCredentialStore, failed func(string)) (*PartialSettingsOwner, error) {
	if secrets == nil {
		return nil, errors.New("settings credential store is unavailable")
	}
	decode := func(raw []byte) ([]byte, bool, error) { return codec.decode(raw, true) }
	prepare := func(raw []byte) ([]byte, bool, error) {
		return codec.AbsorbInferenceSettingsDocument(ctx, raw, secrets, failed)
	}
	store, err := openSettingsStore(path, legacy, codec.DefaultDocument(), codec, decode, prepare)
	if err != nil {
		return nil, err
	}
	return &PartialSettingsOwner{store: store, codec: codec, secrets: secrets, failed: failed}, nil
}

func (s *PartialSettingsOwner) Get() []byte { return s.store.Get() }

// Replace holds one owner gate through secret absorption, persistence and
// ordered notification. notify may read settings but must not call Replace.
// A failed file write can leave the secret store updated, as in Rust; no new
// snapshot or notification is published in that case.
func (s *PartialSettingsOwner) Replace(ctx context.Context, raw []byte, notify func([]byte)) error {
	if s == nil || s.store == nil || s.secrets == nil {
		return errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	safe, _, err := s.codec.AbsorbInferenceSettingsDocument(ctx, raw, s.secrets, s.failed)
	if err != nil {
		return err
	}
	if err = s.store.Replace(safe); err != nil {
		return err
	}
	if notify != nil {
		notify(s.store.Get())
	}
	return nil
}
