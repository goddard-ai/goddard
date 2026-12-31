package storage

import (
	"context"
	"encoding/json"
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

var errAgentPromptToolsDisabled = errors.New("agent tools are disabled")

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

// withAgentPromptTools fences a prompt admission against settings updates.
// It is nonblocking because the caller already owns a host ingress gate;
// waiting here could deadlock a settings update that needs that host.
// work must not call back into this settings owner.
func (s *PartialSettingsOwner) withAgentPromptTools(work func() error) error {
	if s == nil || s.store == nil || work == nil {
		return errors.New("agent prompt settings are unavailable")
	}
	return LiveAgentPromptSettings{Mu: &s.mu, Read: func() ([]byte, error) { return s.store.Get(), nil }}.withAgentPromptTools(work)
}

// AgentPromptSettings holds the settings writer's lock through admission.
type AgentPromptSettings interface{ withAgentPromptTools(func() error) error }

type LiveAgentPromptSettings struct {
	Mu   *sync.Mutex
	Read func() ([]byte, error)
}

func (s LiveAgentPromptSettings) withAgentPromptTools(work func() error) error {
	if s.Mu == nil || s.Read == nil || work == nil {
		return errors.New("agent prompt settings are unavailable")
	}
	if !s.Mu.TryLock() {
		return errAgentPromptGateBusy
	}
	defer s.Mu.Unlock()
	raw, err := s.Read()
	if err != nil {
		return err
	}
	var settings struct {
		Enabled *bool `json:"agent_tools_enabled"`
	}
	if json.Unmarshal(raw, &settings) != nil || settings.Enabled == nil {
		return errors.New("agent prompt settings require reconciliation")
	}
	if !*settings.Enabled {
		return errAgentPromptToolsDisabled
	}
	return work()
}

// Replace holds one owner gate through secret absorption, persistence and
// ordered notification. notify may read settings but must not call Replace.
// A failed file write can leave the secret store updated, as in Rust; no new
// snapshot or notification is published in that case.
func (s *PartialSettingsOwner) Replace(ctx context.Context, raw []byte, notify func([]byte)) error {
	return s.ReplaceChecked(ctx, raw, nil, notify)
}

// ReplaceChecked validates a proposed document against the current snapshot
// under the update gate, before any credential effects. check must not retain
// the proposed bytes or expose its staged credentials.
func (s *PartialSettingsOwner) ReplaceChecked(ctx context.Context, raw []byte, check func(current, proposed []byte) error, notify func([]byte)) error {
	if s == nil || s.store == nil || s.secrets == nil {
		return errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if check != nil {
		proposed, _, err := s.codec.decode(raw, true)
		if err != nil {
			return err
		}
		if err = check(s.store.Get(), proposed); err != nil {
			return err
		}
		raw = proposed
	}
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
