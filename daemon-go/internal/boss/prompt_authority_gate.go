package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"sync"
	"time"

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

// observe waits only before acquiring any other lock or starting a write.
// Runtime callbacks that already hold a route must use TryObserve instead.
func (g *PromptAuthorityGate) observe(ctx context.Context) (*PromptAuthorityLease, error) {
	for {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		lease, err := g.TryObserve()
		if !errors.Is(err, ErrPromptAuthorityBusy) {
			return lease, err
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(15 * time.Millisecond):
		}
	}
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
	return l.resolveRoute(ctx, conn, source, target, false)
}

// AuthorizeLocalPrompt admits only ordinary, distinct tasks. Before Boss
// initialization both task rows and the absence of rotation state are required.
func (l *PromptAuthorityLease) AuthorizeLocalPrompt(ctx context.Context, conn *sql.Conn, source, target string) error {
	route, err := l.resolveRoute(ctx, conn, source, target, true)
	if errors.Is(err, storage.ErrAgentPromptAuthorityBusy) {
		return err
	}
	if err != nil || route.Kind != PromptRouteOrdinary || route.Target != target || route.Sender.Managed() || route.AddressedTarget.EmployeeIncludingRetired() {
		return storage.ErrAgentPromptDenied
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0 AND archived_at IS NULL`, source, target).Scan(&count); err != nil {
		return err
	}
	if count != 2 {
		return storage.ErrAgentPromptDenied
	}
	return nil
}

// AuthorizeLocalParent checks the existing sender before a child has a
// session row. Creation rechecks both rows before committing the child.
func (l *PromptAuthorityLease) AuthorizeLocalParent(ctx context.Context, conn *sql.Conn, source string) error {
	route, err := l.resolveRoute(ctx, conn, source, source, true)
	if err != nil || route.Kind != PromptRouteOrdinary || route.Target != source || route.Sender.Managed() || route.Sender.EmployeeIncludingRetired() {
		return storage.ErrAgentPromptDenied
	}
	var allowed bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND boss_managed=0 AND archived_at IS NULL AND friend_peer_id IS NULL)`, source).Scan(&allowed); err != nil {
		return err
	}
	if !allowed {
		return storage.ErrAgentPromptDenied
	}
	return nil
}

func (l *PromptAuthorityLease) resolveRoute(ctx context.Context, conn *sql.Conn, source, target string, allowUninitialized bool) (PromptRoute, error) {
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
	if allowUninitialized {
		raw, _, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return PromptRoute{}, err
		}
		if len(raw) == 0 {
			j := l.journal
			if j.pendingOld != "" || j.pendingNew != "" || len(j.retired) != 0 || len(j.lineage) != 0 || !j.coordinatorCheckSafe || *l.continuity != (PromptContinuity{}) {
				return PromptRoute{}, storage.ErrAgentPromptDenied
			}
			return PromptRoute{Kind: PromptRouteOrdinary, Target: target}, nil
		}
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

// EnsureProjectConfigurationAuthorityInTransaction accepts a live Boss
// principal or an employee with an explicit admission-scoped Boss grant.
func (l *PromptAuthorityLease) EnsureProjectConfigurationAuthorityInTransaction(ctx context.Context, conn *sql.Conn, session string) error {
	return l.EnsureBossAuthorityInTransaction(ctx, conn, session, "only the boss or a human can configure project submissions")
}

// EnsureBossAuthorityInTransaction also accepts live employees with an
// explicit Boss grant. Keep the lease through the authorized effect.
func (l *PromptAuthorityLease) EnsureBossAuthorityInTransaction(ctx context.Context, conn *sql.Conn, session, denied string) error {
	return l.ensureBossAuthority(ctx, conn, session, errors.New(denied))
}

func (l *PromptAuthorityLease) ensureBossAuthority(ctx context.Context, conn *sql.Conn, session string, denied error) error {
	if err := l.EnsureCoordinatorInTransaction(ctx, conn, session); !errors.Is(err, ErrCoordinatorUnavailable) {
		return err
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return err
	}
	for _, item := range employees {
		employee, err := continuityObject(item)
		if err != nil {
			return err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return err
		}
		if id != session {
			continue
		}
		granted, err := bossBoolDefault(employee, "bossAuthority")
		if err != nil {
			return err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if granted && !expired {
			var archived sql.NullInt64
			if err := conn.QueryRowContext(ctx, "SELECT archived_at FROM sessions WHERE id=?", id).Scan(&archived); err == nil && !archived.Valid {
				return nil
			} else if err != nil && !errors.Is(err, sql.ErrNoRows) {
				return err
			}
		}
		break
	}
	return denied
}
