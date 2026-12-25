package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

var ErrPromptAuthorityBusy = errors.New("Boss authority is busy")

// PromptAuthorityGate serializes cooperating Go Boss mutations and prompt
// observations while retaining the owning daemon's data-directory lock.
type PromptAuthorityGate struct {
	owner          *storage.DataDirectoryOwner
	rotationPath   string
	continuityPath string
}

func NewPromptAuthorityGate(owner *storage.DataDirectoryOwner) (*PromptAuthorityGate, error) {
	if owner == nil || owner.Root() == "" {
		return nil, errors.New("Boss authority root is unavailable")
	}
	bossRoot := filepath.Join(owner.Root(), "boss")
	return &PromptAuthorityGate{owner: owner, rotationPath: filepath.Join(bossRoot, "rotation.json"), continuityPath: filepath.Join(bossRoot, "continuity.json")}, nil
}

// TryMutation reserves the shared gate without waiting. Every Go writer of
// Boss state and either journal must hold this gate until its mutation is
// complete. The release function is idempotent.
func (g *PromptAuthorityGate) TryMutation() (func(), error) {
	if g == nil {
		return nil, errors.New("Boss authority gate is unavailable")
	}
	release, err := g.owner.TryBossAuthority()
	if errors.Is(err, storage.ErrDirectoryOwnerBusy) {
		return nil, ErrPromptAuthorityBusy
	}
	return release, err
}

// PromptAuthorityLease pins both file observations while an admission reads
// the Boss roster under its SQLite write transaction. Close after the entire
// operation; use after Close is rejected.
type PromptAuthorityLease struct {
	mu         sync.RWMutex
	owner      *storage.DataDirectoryOwner
	journal    *PromptRotationJournal
	continuity *PromptContinuity
	release    func()
	closed     bool
}

// TryObserve acquires without waiting, then reads both files under the gate.
// It must not be used until every relevant Boss writer shares this gate.
func (g *PromptAuthorityGate) TryObserve() (*PromptAuthorityLease, error) {
	release, err := g.TryMutation()
	if err != nil {
		return nil, err
	}
	journal, err := LoadPromptRotationJournal(g.rotationPath)
	if err != nil {
		release()
		return nil, err
	}
	continuity, err := LoadPromptContinuity(g.continuityPath)
	if err != nil {
		release()
		return nil, err
	}
	return &PromptAuthorityLease{owner: g.owner, journal: journal, continuity: continuity, release: release}, nil
}

func (l *PromptAuthorityLease) Close() {
	if l == nil {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if !l.closed {
		l.closed = true
		if l.release != nil {
			l.release()
		}
	}
}

func (l *PromptAuthorityLease) ResolveRouteInTransaction(ctx context.Context, conn *sql.Conn, source, target string) (PromptRoute, error) {
	if l == nil {
		return PromptRoute{}, errors.New("Boss authority lease is closed")
	}
	if !l.mu.TryRLock() {
		return PromptRoute{}, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return PromptRoute{}, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return PromptRoute{}, err
	}
	return ResolvePromptRouteInTransaction(ctx, conn, l.journal, source, target)
}

func (l *PromptAuthorityLease) EnsureCoordinatorInTransaction(ctx context.Context, conn *sql.Conn, session string) error {
	if l == nil {
		return errors.New("Boss authority lease is closed")
	}
	if !l.mu.TryRLock() {
		return storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return err
	}
	return EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, l.journal, l.continuity, session)
}

// SaveSnapshotInTransaction writes a revision-checked Boss snapshot alongside
// other writes on the same connection. The caller validates the complete Boss
// state, holds an immediate FULL-synchronous transaction and the authority
// lease until commit, and rolls back the entire transaction on any error.
func (l *PromptAuthorityLease) SaveSnapshotInTransaction(ctx context.Context, conn *sql.Conn, expected *int64, raw json.RawMessage) (int64, error) {
	if l == nil {
		return 0, errors.New("Boss authority lease is closed")
	}
	if !l.mu.TryRLock() {
		return 0, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return 0, errors.New("Boss authority lease is closed")
	}
	return l.saveSnapshotInTransaction(ctx, conn, expected, raw)
}

// Caller holds l.mu for reading and must not retain the lease beyond commit.
func (l *PromptAuthorityLease) saveSnapshotInTransaction(ctx context.Context, conn *sql.Conn, expected *int64, raw json.RawMessage) (int64, error) {
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return 0, err
	}
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return 0, err
	}
	if synchronous < 2 {
		return 0, errors.New("Boss snapshot admission requires FULL synchronous durability")
	}
	next, err := encodeSnapshot(raw)
	if err != nil {
		return 0, err
	}
	return saveSnapshotUnderTransaction(ctx, conn, expected, next, nil, true)
}
