package storage

import "encoding/json"

// CandidateCustomCommands persists command updates without discarding fields
// outside the settings migration. The caller serializes all settings access.
type CandidateCustomCommands struct {
	Path string
	Read func() ([]byte, error)
}

func (s CandidateCustomCommands) ListCustomCommands(actor SettingsActor) ([]CustomCommandSetting, error) {
	snapshot, err := s.Read()
	if err != nil {
		return nil, err
	}
	return ListSnapshotCustomCommands(snapshot, actor)
}

func (s CandidateCustomCommands) UpsertCustomCommand(actor SettingsActor, raw json.RawMessage, newID func() (string, error), notify func([]byte)) ([]CustomCommandSetting, error) {
	snapshot, err := s.Read()
	if err != nil {
		return nil, err
	}
	updated, commands, err := UpsertSnapshotCustomCommand(snapshot, actor, raw, newID)
	if err != nil {
		return nil, err
	}
	if err := s.commit(updated, notify); err != nil {
		return nil, err
	}
	return commands, nil
}

func (s CandidateCustomCommands) RemoveCustomCommand(actor SettingsActor, id, name *string, notify func([]byte)) ([]CustomCommandSetting, error) {
	snapshot, err := s.Read()
	if err != nil {
		return nil, err
	}
	updated, commands, err := RemoveSnapshotCustomCommand(snapshot, actor, id, name)
	if err != nil {
		return nil, err
	}
	if err := s.commit(updated, notify); err != nil {
		return nil, err
	}
	return commands, nil
}

func (s CandidateCustomCommands) commit(updated []byte, notify func([]byte)) error {
	public, err := (PartialDaemonSettingsCodec{}).PublicDocument(updated)
	if err != nil {
		return err
	}
	if err := writeSettingsAtomic(s.Path, updated); err != nil {
		return err
	}
	if notify != nil {
		notify(public)
	}
	return nil
}
