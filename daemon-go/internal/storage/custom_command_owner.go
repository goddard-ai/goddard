package storage

import (
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SettingsActor must be derived from authenticated daemon authority. Managed
// identifies a Boss-managed role, which cannot access this settings surface.
type SettingsActor struct {
	TaskID  string
	Managed bool
}

func customCommandAuthority(snapshot []byte, actor SettingsActor) (string, error) {
	if actor.TaskID == "" {
		if actor.Managed {
			return "", errors.New("invalid settings authority")
		}
		return "", nil
	}
	task, err := wireuuid.Normalize(actor.TaskID)
	if err != nil {
		return "", err
	}
	if actor.Managed {
		return "", errors.New("Boss roles cannot change daemon settings")
	}
	var settings struct {
		AgentSettingsEnabled bool `json:"agent_settings_enabled"`
	}
	if json.Unmarshal(snapshot, &settings) != nil {
		return "", invalidSettings()
	}
	if !settings.AgentSettingsEnabled {
		return "", errors.New("agent settings commands are disabled on this daemon")
	}
	return task, nil
}

func customCommandsFromSnapshot(snapshot []byte) (map[string]json.RawMessage, []CustomCommandSetting, error) {
	var doc map[string]json.RawMessage
	if json.Unmarshal(snapshot, &doc) != nil || doc == nil {
		return nil, nil, invalidSettings()
	}
	commands, err := decodeCustomCommandSettings(doc["custom_commands"])
	return doc, commands, err
}

// ListCustomCommands enforces the current settings gate under the owner lock.
func (s *PartialSettingsOwner) ListCustomCommands(actor SettingsActor) ([]CustomCommandSetting, error) {
	if s == nil || s.store == nil {
		return nil, errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	snapshot := s.store.Get()
	if _, err := customCommandAuthority(snapshot, actor); err != nil {
		return nil, err
	}
	_, commands, err := customCommandsFromSnapshot(snapshot)
	return commands, err
}

// UpsertCustomCommand validates a wire command and atomically updates the
// first entry matching its ID or exact name. notify must not reenter a writer.
func (s *PartialSettingsOwner) UpsertCustomCommand(actor SettingsActor, raw json.RawMessage, newID func() (string, error), notify func([]byte)) ([]CustomCommandSetting, error) {
	if s == nil || s.store == nil {
		return nil, errors.New("settings owner is not initialized")
	}
	batch, err := json.Marshal([]json.RawMessage{raw})
	if err != nil {
		return nil, invalidSettings()
	}
	decoded, err := decodeCustomCommandSettings(batch)
	if err != nil || len(decoded) != 1 {
		return nil, invalidSettings()
	}
	command := decoded[0]
	s.mu.Lock()
	defer s.mu.Unlock()
	snapshot := s.store.Get()
	task, err := customCommandAuthority(snapshot, actor)
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(command.Script) == "" {
		return nil, errors.New("custom commands require a script")
	}
	if task != "" {
		command.CreatedByTask = &task
	}
	if command.ID == "00000000-0000-0000-0000-000000000000" {
		if newID == nil {
			newID = attachmentID
		}
		id, err := newID()
		if err != nil {
			return nil, err
		}
		command.ID, err = wireuuid.Normalize(id)
		if err != nil || command.ID == "00000000-0000-0000-0000-000000000000" {
			return nil, errors.New("invalid custom command identity")
		}
	}
	doc, commands, err := customCommandsFromSnapshot(snapshot)
	if err != nil {
		return nil, err
	}
	index := -1
	for i, existing := range commands {
		if existing.ID == command.ID || (command.Name != nil && existing.Name != nil && *command.Name == *existing.Name) {
			index = i
			break
		}
	}
	if index >= 0 {
		commands[index] = command
	} else {
		commands = append(commands, command)
	}
	if err = s.commitCustomCommands(doc, commands, notify); err != nil {
		return nil, err
	}
	return commands, nil
}

// RemoveCustomCommand removes every entry matching either identity or trimmed
// name. No match and invalid authority leave the snapshot unchanged.
func (s *PartialSettingsOwner) RemoveCustomCommand(actor SettingsActor, id, name *string, notify func([]byte)) ([]CustomCommandSetting, error) {
	if s == nil || s.store == nil {
		return nil, errors.New("settings owner is not initialized")
	}
	var normalized *string
	if id != nil {
		value, err := wireuuid.Normalize(*id)
		if err != nil {
			return nil, err
		}
		normalized = &value
	}
	var trimmed *string
	if name != nil {
		value := strings.TrimSpace(*name)
		if value != "" {
			trimmed = &value
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	snapshot := s.store.Get()
	if _, err := customCommandAuthority(snapshot, actor); err != nil {
		return nil, err
	}
	if normalized == nil && trimmed == nil {
		return nil, errors.New("custom command removal needs an id or a name")
	}
	doc, commands, err := customCommandsFromSnapshot(snapshot)
	if err != nil {
		return nil, err
	}
	filtered := make([]CustomCommandSetting, 0, len(commands))
	for _, command := range commands {
		if (normalized != nil && command.ID == *normalized) || (trimmed != nil && command.Name != nil && *command.Name == *trimmed) {
			continue
		}
		filtered = append(filtered, command)
	}
	if len(filtered) == len(commands) {
		return nil, errors.New("no custom command matches")
	}
	if err = s.commitCustomCommands(doc, filtered, notify); err != nil {
		return nil, err
	}
	return filtered, nil
}

func (s *PartialSettingsOwner) commitCustomCommands(doc map[string]json.RawMessage, commands []CustomCommandSetting, notify func([]byte)) error {
	if len(commands) == 0 {
		delete(doc, "custom_commands")
	} else {
		doc["custom_commands"] = settingsRaw(commands)
	}
	encoded, err := json.Marshal(doc)
	if err != nil {
		return invalidSettings()
	}
	if err = s.store.Replace(encoded); err != nil {
		return err
	}
	if notify != nil {
		notify(s.store.Get())
	}
	return nil
}
