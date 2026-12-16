package storage

import (
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type newSessionSave struct {
	session sessionFields
	columns SessionColumns
	write   *NewSessionWrite // nil for an incognito session
}

func saveStringPointer(fields sessionFields, key string) (*string, error) {
	if !saveNonNull(fields[key]) {
		return nil, nil
	}
	var value string
	if err := json.Unmarshal(fields[key], &value); err != nil {
		return nil, errors.New("invalid " + key)
	}
	return &value, nil
}

func saveJSONPointer(fields sessionFields, key string) *string {
	if !saveNonNull(fields[key]) {
		return nil
	}
	value := string(fields[key])
	return &value
}

// sessionColumnsForSave builds the entire persisted list projection from a
// validated session, rather than treating a detail-loaded value as a skeleton.
func sessionColumnsForSave(session sessionFields) (SessionColumns, error) {
	id, err := sessionID(session)
	if err != nil {
		return SessionColumns{}, err
	}
	project, err := wireuuid.Normalize(metadataString(session, "project_id"))
	if err != nil {
		return SessionColumns{}, err
	}
	generation, err := saveUint(session, "history_generation")
	if err != nil {
		return SessionColumns{}, err
	}
	base := SessionColumns{ID: id, ProjectID: project, HistoryGeneration: generation}
	out, err := TaskMetadataColumns(base, session)
	if err != nil {
		return SessionColumns{}, err
	}
	out.Status = metadataString(session, "status")
	if !oneOf(out.Status, "idle", "connecting", "working", "waiting", "background", "failed") {
		return SessionColumns{}, errors.New("invalid session status")
	}
	out.CreatedAt, err = saveUint(session, "created_at")
	if err != nil {
		return SessionColumns{}, err
	}
	out.UpdatedAt, err = saveUint(session, "updated_at")
	if err != nil {
		return SessionColumns{}, err
	}
	for key, dest := range map[string]**uint64{"last_reply_at": &out.LastReplyAt, "landed_at": &out.LandedAt} {
		*dest, err = saveOptionalUint(session, key)
		if err != nil {
			return SessionColumns{}, err
		}
	}
	for key, dest := range map[string]**string{"auto_title": &out.AutoTitle, "friend_peer_id": &out.FriendPeerID, "friend_peer_name": &out.FriendPeerName} {
		*dest, err = saveStringPointer(session, key)
		if err != nil {
			return SessionColumns{}, err
		}
	}
	for key, dest := range map[string]**string{"side_chat_of": &out.SideChatOf, "spawn_group_root": &out.SpawnGroupRoot} {
		value, err := saveStringPointer(session, key)
		if err != nil {
			return SessionColumns{}, err
		}
		if value != nil {
			id, err := wireuuid.Normalize(*value)
			if err != nil {
				return SessionColumns{}, err
			}
			*dest = &id
		}
	}
	out.BossManaged = metadataBool(session, "boss_managed")
	out.Planning = saveJSONPointer(session, "planning")
	out.RuntimeEventCursor = saveJSONPointer(session, "runtime_event_cursor")
	out.ConfigActivation = saveJSONPointer(session, "config_activation")
	out.WorkActivity = saveJSONPointer(session, "work_activity")
	return out, nil
}

// prepareNewSessionSave applies the Rust admission rule after the caller has
// validated the full AgentSession and checked the removal/membership gate.
// Drafts and skeletons remain client-owned; started incognito sessions live
// in memory without a SQLite write.
func prepareNewSessionSave(session sessionFields) (*newSessionSave, error) {
	if !sessionDetailLoaded(session) || !sessionStarted(session) {
		return nil, nil
	}
	revision, err := saveUint(session, "metadata_revision")
	if err != nil || revision >= math.MaxInt64 {
		return nil, errors.New("invalid task metadata revision")
	}
	generation, err := saveUint(session, "history_generation")
	if err != nil || generation > math.MaxInt64 {
		return nil, errors.New("invalid task history generation")
	}
	columns, err := sessionColumnsForSave(session)
	if err != nil {
		return nil, err
	}
	prepared := &newSessionSave{session: cloneSession(session), columns: columns}
	if metadataBool(session, "incognito") {
		return prepared, nil
	}
	prepared.write, err = PrepareIndexedNewSessionWrite(columns, session)
	if err != nil {
		return nil, err
	}
	return prepared, nil
}
