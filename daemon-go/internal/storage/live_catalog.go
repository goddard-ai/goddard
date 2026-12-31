package storage

import (
	"context"
	"database/sql"
	"encoding/json"
)

func cloneProject(project Project) Project {
	if project.Bookmark != nil {
		value := append([]int{}, (*project.Bookmark)...)
		project.Bookmark = &value
	}
	if project.QABranch != nil {
		value := *project.QABranch
		project.QABranch = &value
	}
	if project.FriendPeerID != nil {
		value := *project.FriendPeerID
		project.FriendPeerID = &value
	}
	if project.Kind != nil {
		value := *project.Kind
		project.Kind = &value
	}
	return project
}

// ReplaceProjects installs an ordered, detached project list. The daemon must
// coordinate this with its other state mutations and persistence.
func (s *LiveSessions) ReplaceProjects(projects []Project) {
	copy := make([]Project, len(projects))
	for i, project := range projects {
		copy[i] = cloneProject(project)
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	s.projects = copy
}

// CatalogSnapshot captures project order and lightweight session projections
// under one lock, without cloning message or activity contents.
func (s *LiveSessions) CatalogSnapshot() ([]Project, []SessionListEntry) {
	s.mu.Lock()
	defer s.mu.Unlock()
	projects := make([]Project, len(s.projects))
	for i, project := range s.projects {
		projects[i] = cloneProject(project)
	}
	sessions := make([]SessionListEntry, 0, len(s.order))
	for _, id := range s.order {
		sessions = append(sessions, ProjectLiveSession(s.sessions[id]))
	}
	return projects, sessions
}

// MetadataSnapshot returns detached live sessions and projects for metadata
// planning. The host must serialize membership and metadata mutations until
// it commits or discards the resulting plan.
func (s *LiveSessions) MetadataSnapshot() ([]Project, []map[string]json.RawMessage) {
	s.mu.Lock()
	defer s.mu.Unlock()
	projects := make([]Project, len(s.projects))
	for i, project := range s.projects {
		projects[i] = cloneProject(project)
	}
	sessions := make([]map[string]json.RawMessage, 0, len(s.order))
	for _, id := range s.order {
		sessions = append(sessions, cloneSession(s.sessions[id]))
	}
	return projects, sessions
}

// LoadLiveSessions initializes live state from the migrated database catalog.
// The caller must own the daemon data-directory lock before invoking it.
func LoadLiveSessions(ctx context.Context, db *sql.DB) (*LiveSessions, error) {
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	catalog, err := LoadCatalog(ctx, conn)
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	state := NewLiveSessions(db)
	state.ReplaceProjects(catalog.Projects)
	for _, session := range catalog.Sessions {
		encoded, err := json.Marshal(session)
		if err != nil {
			return nil, err
		}
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(encoded, &fields); err != nil {
			return nil, err
		}
		if err := state.Put(fields); err != nil {
			return nil, err
		}
	}
	return state, nil
}

// SessionCount includes skeletons without reading their transcripts.
func (s *LiveSessions) SessionCount() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return len(s.sessions)
}

// SessionModelUse contains the fields needed for agent model discovery.
// Snapshot only these fields so listing models never clones a transcript.
type SessionModelUse struct {
	Provider string  `json:"provider,omitempty"`
	Model    string  `json:"model"`
	Effort   *string `json:"reasoningEffort,omitempty"`
	Tier     *string `json:"serviceTier,omitempty"`
	Window   *string `json:"contextWindow,omitempty"`
	Updated  uint64  `json:"lastUsedAt"`
}

func (s *LiveSessions) SessionModelUses() ([]SessionModelUse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := make([]SessionModelUse, 0, len(s.order))
	for _, id := range s.order {
		row := s.sessions[id]
		var incognito bool
		if v := row["incognito"]; v != nil {
			if err := json.Unmarshal(v, &incognito); err != nil {
				return nil, err
			}
		}
		if incognito {
			continue
		}
		item := SessionModelUse{Provider: jsonString(row["provider"]), Model: "default"}
		if v := row["model"]; v != nil && string(v) != "null" {
			if err := json.Unmarshal(v, &item.Model); err != nil {
				return nil, err
			}
		}
		for _, field := range []struct {
			key  string
			dest any
		}{{"updated_at", &item.Updated}, {"reasoning_effort", &item.Effort}, {"service_tier", &item.Tier}, {"context_window", &item.Window}} {
			if v := row[field.key]; v != nil {
				if err := json.Unmarshal(v, field.dest); err != nil {
					return nil, err
				}
			}
		}
		out = append(out, item)
	}
	return out, nil
}

// IsPlanning reports the persisted kind marker without cloning the transcript.
// The runtime separately certifies the matching roster entry on admission.
func (s *LiveSessions) IsPlanning(task string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	row := s.sessions[task]
	return metadataBool(row, "boss_managed") && metadataPresent(row, "planning")
}
