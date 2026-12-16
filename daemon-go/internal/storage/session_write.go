package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SessionColumnWrite is an already validated session list projection.
// DetailLoaded controls the history-generation fence for skeletons.
type SessionColumnWrite struct {
	Columns      SessionColumns
	DetailLoaded bool
}

// SessionColumnBatch is a detached list-column batch. It does not persist
// transcript details, messages, indexes, projects, or removals.
type SessionColumnBatch struct {
	sessions    []SessionColumnWrite
	allowCreate bool
}

func clonePtr[T any](p *T) *T {
	if p == nil {
		return nil
	}
	v := *p
	return &v
}
func cloneColumns(s SessionColumns) SessionColumns {
	s.AutoTitle = clonePtr(s.AutoTitle)
	s.Model = clonePtr(s.Model)
	s.LastReplyAt = clonePtr(s.LastReplyAt)
	s.ArchivedAt = clonePtr(s.ArchivedAt)
	s.PinnedAt = clonePtr(s.PinnedAt)
	s.DormantAt = clonePtr(s.DormantAt)
	s.DormantExemptUntil = clonePtr(s.DormantExemptUntil)
	s.LandedAt = clonePtr(s.LandedAt)
	s.Workspace = clonePtr(s.Workspace)
	s.SideChatOf = clonePtr(s.SideChatOf)
	s.Planning = clonePtr(s.Planning)
	s.RuntimeEventCursor = clonePtr(s.RuntimeEventCursor)
	s.FriendPeerID = clonePtr(s.FriendPeerID)
	s.FriendPeerName = clonePtr(s.FriendPeerName)
	s.ReasoningEffort = clonePtr(s.ReasoningEffort)
	s.ConfigActivation = clonePtr(s.ConfigActivation)
	s.TaskConfiguration = clonePtr(s.TaskConfiguration)
	s.WorkActivity = clonePtr(s.WorkActivity)
	s.SpawnGroupRoot = clonePtr(s.SpawnGroupRoot)
	return s
}

// PrepareSessionColumnBatch detaches a validated list projection before the
// database writer is acquired. Scoped batches cannot create missing sessions.
// The caller decides which sessions are eligible for persistence and supplies
// Rust-compatible enum tags and encoded JSON columns.
func PrepareSessionColumnBatch(sessions []SessionColumnWrite, allowCreate bool) (*SessionColumnBatch, error) {
	batch := &SessionColumnBatch{allowCreate: allowCreate}
	seen := map[string]bool{}
	for _, item := range sessions {
		s := cloneColumns(item.Columns)
		var err error
		s.ID, err = wireuuid.Normalize(s.ID)
		if err != nil {
			return nil, fmt.Errorf("invalid session ID: %w", err)
		}
		s.ProjectID, err = wireuuid.Normalize(s.ProjectID)
		if err != nil {
			return nil, fmt.Errorf("invalid project ID: %w", err)
		}
		if seen[s.ID] {
			return nil, errors.New("duplicate session ID in batch")
		}
		seen[s.ID] = true
		if s.MetadataRevision > math.MaxInt64 || s.HistoryGeneration > math.MaxInt64 {
			return nil, errors.New("session revision exceeds SQLite range")
		}
		batch.sessions = append(batch.sessions, SessionColumnWrite{Columns: s, DetailLoaded: item.DetailLoaded})
	}
	return batch, nil
}

func sqliteUint(value *uint64) any {
	if value == nil {
		return nil
	}
	return int64(*value)
}

// Write applies prepared list columns on a caller-owned SQLite transaction.
// It returns only IDs actually written; the owner must publish any dirty-mark
// changes only after that transaction commits. It does not write session detail
// and refuses loaded new sessions or advances to an existing history generation.
func (b *SessionColumnBatch) Write(ctx context.Context, conn *sql.Conn) ([]string, error) {
	if b == nil || conn == nil {
		return nil, errors.New("session column batch is not initialized")
	}
	written := make([]string, 0, len(b.sessions))
	for _, item := range b.sessions {
		s := item.Columns
		var generation int64
		err := conn.QueryRowContext(ctx, "SELECT history_generation FROM sessions WHERE id=?", s.ID).Scan(&generation)
		if err != nil && err != sql.ErrNoRows {
			return nil, err
		}
		if err == nil && generation < 0 {
			return nil, errors.New("invalid stored history generation")
		}
		if err == sql.ErrNoRows && !b.allowCreate {
			continue
		}
		if err == sql.ErrNoRows && item.DetailLoaded {
			return nil, errors.New("cannot create a loaded session without its detail")
		}
		if err == nil && (uint64(generation) > s.HistoryGeneration || (!item.DetailLoaded && uint64(generation) != s.HistoryGeneration)) {
			continue
		}
		if err == nil && uint64(generation) < s.HistoryGeneration {
			return nil, errors.New("cannot advance session history without its detail")
		}
		_, err = conn.ExecContext(ctx, upsertSessionColumns, s.ID, s.ProjectID, s.Title, s.AutoTitle, s.Provider, s.Model, s.Status, int64(s.CreatedAt), int64(s.UpdatedAt), sqliteUint(s.LastReplyAt), sqliteUint(s.ArchivedAt), sqliteUint(s.PinnedAt), sqliteUint(s.DormantAt), sqliteUint(s.DormantExemptUntil), sqliteUint(s.LandedAt), s.Workspace, s.SideChatOf, s.AgentRenameAllowed, s.BossManaged, s.Planning, s.RuntimeEventCursor, s.FriendPeerID, s.FriendPeerName, s.ReasoningEffort, s.ConfigActivation, int64(s.MetadataRevision), int64(s.HistoryGeneration), s.TaskConfiguration, s.WorkActivity, s.SpawnGroupRoot)
		if err != nil {
			return nil, err
		}
		written = append(written, s.ID)
	}
	return written, nil
}

// Kept in step with waku-store UPSERT_SESSION, including metadata and activity
// conflict resolution. History-generation fencing occurs before this statement.
const upsertSessionColumns = `INSERT INTO sessions(
         id, project_id, title, auto_title, provider, model, status,
         created_at, updated_at, last_reply_at, archived_at, pinned_at,
         dormant_at, dormant_exempt_until, landed_at, workspace, side_chat_of,
         agent_rename_allowed, boss_managed, planning, runtime_event_cursor,
         friend_peer_id, friend_peer_name, reasoning_effort, config_activation, metadata_revision, history_generation, task_configuration, work_activity, spawn_group_root
     ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)
     ON CONFLICT(id) DO UPDATE SET
         project_id    = excluded.project_id,
         title         = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.title ELSE sessions.title END,
         auto_title    = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.auto_title ELSE sessions.auto_title END,
         provider      = excluded.provider,
         model         = excluded.model,
         status        = excluded.status,
         created_at    = excluded.created_at,
         updated_at    = excluded.updated_at,
         last_reply_at = excluded.last_reply_at,
         archived_at   = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.archived_at ELSE sessions.archived_at END,
         pinned_at     = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.pinned_at ELSE sessions.pinned_at END,
         dormant_at    = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.dormant_at ELSE sessions.dormant_at END,
         dormant_exempt_until = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.dormant_exempt_until ELSE sessions.dormant_exempt_until END,
         landed_at     = COALESCE(sessions.landed_at, excluded.landed_at),
         work_activity = CASE WHEN
             COALESCE(json_extract(excluded.work_activity, '$.at'), 0) >
             COALESCE(json_extract(sessions.work_activity, '$.at'), 0)
             OR (
                 json_extract(excluded.work_activity, '$.at') = json_extract(sessions.work_activity, '$.at')
                 AND (
                     json_extract(excluded.work_activity, '$.landed'),
                     COALESCE(json_extract(excluded.work_activity, '$.land_conflict'), '')
                 ) > (
                     json_extract(sessions.work_activity, '$.landed'),
                     COALESCE(json_extract(sessions.work_activity, '$.land_conflict'), '')
                 )
             )
             THEN excluded.work_activity ELSE sessions.work_activity END,
         workspace     = excluded.workspace,
         side_chat_of  = excluded.side_chat_of,
         spawn_group_root = COALESCE(sessions.spawn_group_root, excluded.spawn_group_root),
         agent_rename_allowed = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.agent_rename_allowed ELSE sessions.agent_rename_allowed END,
         boss_managed = excluded.boss_managed,
         planning = excluded.planning,
         runtime_event_cursor = excluded.runtime_event_cursor,
         friend_peer_id = excluded.friend_peer_id,
         friend_peer_name = excluded.friend_peer_name,
         reasoning_effort = excluded.reasoning_effort,
         config_activation = excluded.config_activation,
         task_configuration = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.task_configuration ELSE sessions.task_configuration END,
         metadata_revision = MAX(sessions.metadata_revision, excluded.metadata_revision),
         history_generation = MAX(sessions.history_generation, excluded.history_generation)`
