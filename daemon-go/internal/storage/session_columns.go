package storage

import (
	"context"
	"database/sql"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SessionColumns is the stored list-only projection. JSON-valued columns are
// left as encoded strings until their Rust-compatible types and migrations are
// ported. It must not be sent as an AgentSession or saved as transcript detail.
type SessionColumns struct {
	ID, ProjectID, Title, Provider, Status                                     string
	AutoTitle, Model                                                           *string
	CreatedAt, UpdatedAt                                                       uint64
	LastReplyAt, ArchivedAt, PinnedAt, DormantAt, DormantExemptUntil, LandedAt *uint64
	Workspace, SideChatOf, Planning, RuntimeEventCursor                        *string
	AgentRenameAllowed, BossManaged                                            bool
	FriendPeerID, FriendPeerName, ReasoningEffort, ConfigActivation            *string
	MetadataRevision, HistoryGeneration                                        uint64
	TaskConfiguration, WorkActivity, SpawnGroupRoot                            *string
}

// LoadSessionColumns reads only the same columns as Rust's startup list query;
// it never loads session_details, messages, turns or transcript blocks.
// Wire enum and JSON interpretation is deferred to the session projection.
func LoadSessionColumns(ctx context.Context, conn *sql.Conn) ([]SessionColumns, error) {
	return querySessionColumns(ctx, conn, "")
}
func querySessionColumns(ctx context.Context, conn *sql.Conn, id string) ([]SessionColumns, error) {
	query := `SELECT id, project_id, title, auto_title, provider, model, status, created_at, updated_at, last_reply_at, archived_at, pinned_at, dormant_at, dormant_exempt_until, landed_at, workspace, side_chat_of, agent_rename_allowed, boss_managed, planning, runtime_event_cursor, friend_peer_id, friend_peer_name, reasoning_effort, config_activation, metadata_revision, history_generation, task_configuration, work_activity, spawn_group_root FROM sessions`
	var rows *sql.Rows
	var err error
	if id == "" {
		rows, err = conn.QueryContext(ctx, query+" ORDER BY updated_at")
	} else {
		rows, err = conn.QueryContext(ctx, query+" WHERE id=?", id)
	}
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := make([]SessionColumns, 0)
	for rows.Next() {
		var id, project, title, provider, status string
		var autoTitle, model, workspace, side, planning, cursor, peer, peerName, effort, activation, configuration, activity, spawn sql.NullString
		var created, updated, rename, boss, revision, generation int64
		var last, archived, pinned, dormant, exempt, landed sql.NullInt64
		if err := rows.Scan(&id, &project, &title, &autoTitle, &provider, &model, &status, &created, &updated, &last, &archived, &pinned, &dormant, &exempt, &landed, &workspace, &side, &rename, &boss, &planning, &cursor, &peer, &peerName, &effort, &activation, &revision, &generation, &configuration, &activity, &spawn); err != nil {
			continue
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			continue
		}
		project, err = wireuuid.Normalize(project)
		if err != nil || revision < 0 || generation < 0 {
			continue
		}
		result = append(result, SessionColumns{ID: id, ProjectID: project, Title: title, AutoTitle: nullableString(autoTitle), Provider: provider, Model: nullableString(model), Status: status, CreatedAt: uint64(created), UpdatedAt: uint64(updated), LastReplyAt: nullableUint(last), ArchivedAt: nullableUint(archived), PinnedAt: nullableUint(pinned), DormantAt: nullableUint(dormant), DormantExemptUntil: nullableUint(exempt), LandedAt: nullableUint(landed), Workspace: nullableString(workspace), SideChatOf: nullableString(side), AgentRenameAllowed: rename != 0, BossManaged: boss != 0, Planning: nullableString(planning), RuntimeEventCursor: nullableString(cursor), FriendPeerID: nullableString(peer), FriendPeerName: nullableString(peerName), ReasoningEffort: nullableString(effort), ConfigActivation: nullableString(activation), MetadataRevision: uint64(revision), HistoryGeneration: uint64(generation), TaskConfiguration: nullableString(configuration), WorkActivity: nullableString(activity), SpawnGroupRoot: nullableString(spawn)})
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return result, nil
}
func nullableString(value sql.NullString) *string {
	if !value.Valid {
		return nil
	}
	return &value.String
}
func nullableUint(value sql.NullInt64) *uint64 {
	if !value.Valid {
		return nil
	}
	converted := uint64(value.Int64)
	return &converted
}
