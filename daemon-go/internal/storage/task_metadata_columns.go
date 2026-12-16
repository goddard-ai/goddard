package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TaskMetadataColumns applies a planned session's user-owned metadata to a
// detached copy of its original stored columns. The caller must use the same
// captured baseline and validate the metadata command before persisting it.
// Unrelated daemon-owned columns are retained.
func TaskMetadataColumns(original SessionColumns, session map[string]json.RawMessage) (SessionColumns, error) {
	out := cloneColumns(original)
	id, err := sessionID(session)
	if err != nil {
		return SessionColumns{}, err
	}
	storedID, err := wireuuid.Normalize(original.ID)
	if err != nil || id != storedID {
		return SessionColumns{}, errors.New("session identity mismatch")
	}
	project := metadataString(session, "project_id")
	project, err = wireuuid.Normalize(project)
	storedProject, storedErr := wireuuid.Normalize(original.ProjectID)
	if err != nil || storedErr != nil || project != storedProject {
		return SessionColumns{}, errors.New("session project mismatch")
	}
	generation, err := metadataUint(session, "history_generation")
	if err != nil || generation != original.HistoryGeneration {
		return SessionColumns{}, errors.New("session history generation mismatch")
	}
	revision, err := metadataUint(session, "metadata_revision")
	if err != nil || revision > math.MaxInt64 || revision < original.MetadataRevision {
		return SessionColumns{}, errors.New("invalid task metadata revision")
	}
	updated, err := metadataUint(session, "updated_at")
	if err != nil {
		return SessionColumns{}, err
	}
	var title string
	if raw, ok := session["title"]; !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &title) != nil {
		return SessionColumns{}, errors.New("invalid task title")
	}
	var allowed bool
	if raw, ok := session["agent_rename_allowed"]; ok && (bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &allowed) != nil) {
		return SessionColumns{}, errors.New("invalid rename permission")
	}
	out.Title = title
	out.AgentRenameAllowed = allowed
	out.MetadataRevision = revision
	out.UpdatedAt = updated
	for key, dest := range map[string]**uint64{"archived_at": &out.ArchivedAt, "pinned_at": &out.PinnedAt, "dormant_at": &out.DormantAt, "dormant_exempt_until": &out.DormantExemptUntil} {
		raw := bytes.TrimSpace(session[key])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			*dest = nil
			continue
		}
		var value uint64
		if json.Unmarshal(raw, &value) != nil {
			return SessionColumns{}, errors.New("invalid " + key)
		}
		*dest = &value
	}
	rawWorkspace := session["workspace"]
	if len(rawWorkspace) == 0 {
		out.Workspace = nil
	} else {
		ws, ok := decodeWorkspace(rawWorkspace)
		if !ok {
			return SessionColumns{}, errors.New("invalid workspace")
		}
		if ws["kind"] == "local" {
			out.Workspace = nil
		} else {
			if ws["kind"] == "worktree" {
				parts, err := strictFields(rawWorkspace, "name")
				if err != nil {
					return SessionColumns{}, err
				}
				name := ""
				if raw, exists := parts["name"]; exists && json.Unmarshal(raw, &name) != nil {
					return SessionColumns{}, errors.New("invalid workspace name")
				}
				ws["name"] = name
			}
			encoded, err := json.Marshal(ws)
			if err != nil {
				return SessionColumns{}, err
			}
			v := string(encoded)
			out.Workspace = &v
		}
	}
	provider := metadataString(session, "provider")
	provider, ok := canonicalProvider(provider)
	if !ok {
		return SessionColumns{}, errors.New("invalid provider")
	}
	mode := metadataString(session, "runtime_mode")
	if mode == "plan" {
		mode = "ask"
	}
	if !oneOf(mode, "ask", "autoAcceptEdits", "auto", "fullAccess") {
		return SessionColumns{}, errors.New("invalid runtime mode")
	}
	opts := map[string]any{"mode": mode}
	for field, wire := range map[string]string{"model": "model", "reasoning_effort": "reasoningEffort", "service_tier": "serviceTier", "context_window": "contextWindow"} {
		raw := bytes.TrimSpace(session[field])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			opts[wire] = nil
			continue
		}
		var v string
		if json.Unmarshal(raw, &v) != nil {
			return SessionColumns{}, errors.New("invalid " + field)
		}
		opts[wire] = v
	}
	autoRoute := false
	if raw, ok := session["auto_route"]; ok && (bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &autoRoute) != nil) {
		return SessionColumns{}, errors.New("invalid auto_route")
	}
	var route any
	if raw := bytes.TrimSpace(session["route_decision"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		v, ok := decodeRouteDecision(raw)
		if !ok {
			return SessionColumns{}, errors.New("invalid route decision")
		}
		route = v
	}
	config, err := json.Marshal(map[string]any{"type": "configuration", "configuration": map[string]any{"provider": provider, "options": opts}, "auto_route": autoRoute, "route_decision": route})
	if err != nil {
		return SessionColumns{}, err
	}
	value := string(config)
	out.TaskConfiguration = &value
	out.Provider = provider
	if v, ok := opts["model"].(string); ok {
		out.Model = &v
	} else {
		out.Model = nil
	}
	if v, ok := opts["reasoningEffort"].(string); ok {
		out.ReasoningEffort = &v
	} else {
		out.ReasoningEffort = nil
	}
	return out, nil
}
