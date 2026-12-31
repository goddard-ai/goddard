package storage

import (
	"bytes"
	"encoding/json"
)

// RuntimeEvictable requires hydrated proof that no work is parked and the
// conversation can be reopened. A skeleton alone cannot provide that proof.
func (s *LiveSessions) RuntimeEvictable(task string, persistentCodex bool) bool {
	s.mu.Lock()
	row := s.sessions[task]
	if row == nil || !sessionDetailLoaded(row) || metadataString(row, "status") != "idle" || metadataBool(row, "incognito") {
		s.mu.Unlock()
		return false
	}
	if queue := bytes.TrimSpace(row["queued_messages"]); len(queue) > 0 && !emptyIdleArray(queue) {
		s.mu.Unlock()
		return false
	}
	if !sessionStarted(row) {
		empty := emptyIdleArray(row["messages"]) && emptyIdleArray(row["turns"])
		s.mu.Unlock()
		return empty
	}
	// Decode the potentially long turn history outside the catalog lock.
	turnsJSON := bytes.Clone(row["turns"])
	saved := bytes.Clone(row["provider_cursor"])
	provider := metadataString(row, "provider")
	persistentCodex = persistentCodex && !metadataBool(row, "boss_managed")
	s.mu.Unlock()
	cursor, err := LaunchCursor(provider, saved)
	if err != nil || len(cursor) == 0 {
		return false
	}
	resume, err := stableResumeID(provider, persistentCodex, cursor, nil)
	if err != nil || (resume == "" && !oneOf(provider, "muse", "pi", "ohMyPi")) {
		return false
	}
	var turns []struct{ Status string }
	if json.Unmarshal(turnsJSON, &turns) != nil {
		return false
	}
	for _, turn := range turns {
		if turn.Status == "running" {
			return false
		}
	}
	return true
}

func emptyIdleArray(raw json.RawMessage) bool {
	raw = bytes.TrimSpace(raw)
	return len(raw) >= 2 && raw[0] == '[' && raw[len(raw)-1] == ']' && len(bytes.TrimSpace(raw[1:len(raw)-1])) == 0
}
