package transport

import (
	"encoding/json"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// These projections match the Rust hub's catalog diff keys. Other persisted
// fields do not cause a task-state notification when a client saves them.
type catalogProject struct {
	Name      string `json:"name"`
	Path      string `json:"path"`
	CreatedAt uint64 `json:"created_at"`
}

type catalogSession struct {
	Title              string  `json:"title"`
	AutoTitle          *string `json:"auto_title"`
	ProjectID          string  `json:"project_id"`
	Provider           string  `json:"provider"`
	Model              *string `json:"model"`
	ReasoningEffort    *string `json:"reasoning_effort"`
	Status             string  `json:"status"`
	CreatedAt          uint64  `json:"created_at"`
	LastReplyAt        *uint64 `json:"last_reply_at"`
	ArchivedAt         *uint64 `json:"archived_at"`
	PinnedAt           *uint64 `json:"pinned_at"`
	DormantAt          *uint64 `json:"dormant_at"`
	DormantExemptUntil *uint64 `json:"dormant_exempt_until"`
}

func catalogEntries[T any](raw json.RawMessage) (map[string]T, bool) {
	var items []json.RawMessage
	if len(raw) == 0 || json.Unmarshal(raw, &items) != nil || items == nil {
		return nil, false
	}
	entries := make(map[string]T, len(items))
	for _, item := range items {
		var identity struct {
			ID string `json:"id"`
		}
		var value T
		if json.Unmarshal(item, &identity) != nil || json.Unmarshal(item, &value) != nil {
			return nil, false
		}
		id, err := wireuuid.Normalize(identity.ID)
		if err != nil {
			return nil, false
		}
		entries[id] = value
	}
	return entries, true
}

// Reconciliation happens only after an executed, successful request. Parsing
// both halves before locking keeps an unexpected backend response from partly
// replacing the catalog.
func (h *Hub) reconcileTaskCatalog(kind string, command map[string]json.RawMessage, outcome json.RawMessage, source *Subscription) {
	if kind == "removeProject" {
		var projectID string
		if json.Unmarshal(command["projectId"], &projectID) != nil {
			return
		}
		projectID, err := wireuuid.Normalize(projectID)
		if err != nil {
			return
		}
		h.mu.Lock()
		defer h.mu.Unlock()
		_, changed := h.catalogProjects[projectID]
		delete(h.catalogProjects, projectID)
		for id, session := range h.catalogSessions {
			if session.ProjectID == projectID {
				delete(h.catalogSessions, id)
				changed = true
			}
		}
		if changed {
			h.broadcastTaskStateChangedLocked(source)
		}
		return
	}
	if kind != "loadTaskState" && kind != "saveTaskState" {
		return
	}
	var response struct {
		Payload struct {
			Type     string          `json:"type"`
			Projects json.RawMessage `json:"projects"`
			Sessions json.RawMessage `json:"sessions"`
		} `json:"payload"`
	}
	if json.Unmarshal(outcome, &response) != nil {
		return
	}
	projectsRaw := response.Payload.Projects
	if kind == "loadTaskState" && response.Payload.Type != "taskState" {
		return
	}
	if kind == "saveTaskState" {
		if response.Payload.Type != "taskStateSaved" {
			return
		}
		projectsRaw = command["projects"]
	}
	projects, ok := catalogEntries[catalogProject](projectsRaw)
	if !ok {
		return
	}
	sessions, ok := catalogEntries[catalogSession](response.Payload.Sessions)
	if !ok {
		return
	}
	for id, session := range sessions {
		projectID, err := wireuuid.Normalize(session.ProjectID)
		if err != nil {
			return
		}
		session.ProjectID = projectID
		sessions[id] = session
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if kind == "loadTaskState" {
		h.catalogProjects, h.catalogSessions = projects, sessions
		return
	}
	changed := false
	for id, project := range projects {
		previous, exists := h.catalogProjects[id]
		if !exists || previous != project {
			changed = true
		}
		h.catalogProjects[id] = project
	}
	for id, session := range sessions {
		previous, exists := h.catalogSessions[id]
		if !exists || !reflect.DeepEqual(previous, session) {
			changed = true
		}
		h.catalogSessions[id] = session
	}
	if changed {
		h.broadcastTaskStateChangedLocked(source)
	}
}
