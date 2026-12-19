package storage

import (
	"context"
	"database/sql"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableLink is the Rust-compatible ownership and durable replay cursor for
// one task. An applying link requires reconciliation after interruption.
type StableLink struct {
	SessionID, Namespace, RuntimeSessionID, RuntimeInstance string
	Generation, AppliedSeq, UpdatedAt                       uint64
	Status                                                  string
}

func (r StableLink) normalized() (StableLink, error) {
	var err error
	if r.SessionID, err = wireuuid.Normalize(r.SessionID); err != nil {
		return r, err
	}
	if r.RuntimeSessionID, err = wireuuid.Normalize(r.RuntimeSessionID); err != nil {
		return r, err
	}
	if r.RuntimeInstance, err = wireuuid.Normalize(r.RuntimeInstance); err != nil {
		return r, err
	}
	if r.Generation > math.MaxInt64 || r.AppliedSeq > math.MaxInt64 || r.UpdatedAt > math.MaxInt64 {
		return r, errors.New("stable runtime value exceeds SQLite range")
	}
	return r, nil
}

// SaveStableLink records a controller-owned link using the existing Rust schema.
// Callers must serialize ownership changes with any live session writer.
func SaveStableLink(ctx context.Context, conn *sql.Conn, row StableLink) error {
	row, err := row.normalized()
	if err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_links (session_id,namespace,runtime_session_id,runtime_instance,generation,applied_seq,status,updated_at) VALUES (?,?,?,?,?,?,?,?) ON CONFLICT(session_id) DO UPDATE SET namespace=excluded.namespace,runtime_session_id=excluded.runtime_session_id,runtime_instance=excluded.runtime_instance,generation=excluded.generation,applied_seq=excluded.applied_seq,status=excluded.status,updated_at=excluded.updated_at`, row.SessionID, row.Namespace, row.RuntimeSessionID, row.RuntimeInstance, int64(row.Generation), int64(row.AppliedSeq), row.Status, int64(row.UpdatedAt))
	return err
}

func LoadStableLink(ctx context.Context, conn *sql.Conn, sessionID string) (*StableLink, error) {
	id, err := wireuuid.Normalize(sessionID)
	if err != nil {
		return nil, err
	}
	row := StableLink{SessionID: id}
	var generation, applied, updated int64
	err = conn.QueryRowContext(ctx, `SELECT namespace,runtime_session_id,runtime_instance,generation,applied_seq,status,updated_at FROM stable_runtime_links WHERE session_id=?`, id).Scan(&row.Namespace, &row.RuntimeSessionID, &row.RuntimeInstance, &generation, &applied, &row.Status, &updated)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if generation < 0 || applied < 0 || updated < 0 {
		return nil, errors.New("invalid stable runtime link values")
	}
	row.Generation, row.AppliedSeq, row.UpdatedAt = uint64(generation), uint64(applied), uint64(updated)
	row, err = row.normalized()
	if err != nil {
		return nil, err
	}
	return &row, nil
}

// StableLinkForSession reads the durable owner. The caller must hold its task
// lifecycle gate if it will act on the result.
func (s *LiveSessions) StableLinkForSession(ctx context.Context, sessionID string) (*StableLink, error) {
	if s == nil || s.db == nil {
		return nil, errors.New("session database is unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	return LoadStableLink(ctx, conn, sessionID)
}

func updateStableLink(ctx context.Context, conn *sql.Conn, expected StableLink, status string, seq uint64) error {
	if seq > math.MaxInt64 {
		return errors.New("stable runtime sequence exceeds SQLite range")
	}
	result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_links SET status=?,applied_seq=? WHERE session_id=? AND namespace=? AND runtime_session_id=? AND runtime_instance=? AND generation=? AND applied_seq=? AND status=?`, status, int64(seq), expected.SessionID, expected.Namespace, expected.RuntimeSessionID, expected.RuntimeInstance, int64(expected.Generation), int64(expected.AppliedSeq), expected.Status)
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("stable runtime checkpoint owner or cursor changed")
	}
	return nil
}

// BeginStableCheckpoint fences the page before applying it in memory. This is
// its own commit, so a crash leaves an applying row for reconciliation.
func BeginStableCheckpoint(ctx context.Context, conn *sql.Conn, row StableLink) (StableLink, error) {
	row, err := row.normalized()
	if err != nil {
		return row, err
	}
	if row.Status != "live" {
		return row, errors.New("stable runtime link needs reconciliation")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return row, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if err = updateStableLink(ctx, conn, row, "applying", row.AppliedSeq); err != nil {
		return row, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return row, err
	}
	row.Status = "applying"
	return row, nil
}

// CommitStableCheckpoint commits the prepared transcript and its applied
// cursor together. The caller must hold the session's lifecycle/write gate,
// publish the candidate only on success, and acknowledge the host afterwards.
// This is a storage primitive; it does not project or validate runtime events.
// On any error, including an uncertain COMMIT result, stop and reconcile the
// stored link and transcript before attempting further application or ack.
func CommitStableCheckpoint(ctx context.Context, conn *sql.Conn, applying StableLink, sequence uint64, write *ExistingSessionWrite) error {
	_, err := commitStableCheckpoint(ctx, conn, applying, sequence, write)
	return err
}

func commitStableCheckpoint(ctx context.Context, conn *sql.Conn, applying StableLink, sequence uint64, write *ExistingSessionWrite, lifecycle ...[]StableResourceLifecycleEvent) (*SessionWriteBaseline, error) {
	row, err := applying.normalized()
	if err != nil {
		return nil, err
	}
	if row.Status != "applying" || sequence <= row.AppliedSeq || sequence > math.MaxInt64 || write == nil || write.baseline.id != row.SessionID {
		return nil, errors.New("invalid stable runtime checkpoint")
	}
	if !sessionDetailLoaded(write.session) || !sessionStarted(write.session) {
		return nil, errors.New("stable runtime checkpoint requires a loaded, persistent session")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if err = write.Write(ctx, conn); err != nil {
		return nil, err
	}
	var events []StableResourceLifecycleEvent
	if len(lifecycle) > 0 {
		events = lifecycle[0]
	}
	if len(lifecycle) > 1 {
		return nil, errors.New("invalid resource lifecycle batch")
	}
	if err = appendStableResourceLifecycle(ctx, conn, row, len(lifecycle) == 1, events); err != nil {
		return nil, err
	}
	if err = recordUntrackedCancelTerminal(ctx, conn, row, len(lifecycle) == 1, events); err != nil {
		return nil, err
	}
	if err = updateStableLink(ctx, conn, row, "live", sequence); err != nil {
		return nil, err
	}
	baseline, err := sessionBaselineInTransaction(ctx, conn, row.SessionID)
	if err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	return baseline, nil
}
