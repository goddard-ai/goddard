package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
)

var ErrDirectoryOwnerBusy = errors.New("data directory authority is busy")

// DataDirectoryOwner retains the daemon lock and the single process-local Boss
// operation gate. It must outlive every store and runtime using the directory.
type DataDirectoryOwner struct {
	mu     sync.Mutex
	root   string
	lock   *os.File
	busy   bool
	closed bool
}

func OpenDataDirectoryOwner(directory string, logf func(string, ...any)) (*DataDirectoryOwner, error) {
	if directory == "" {
		return nil, errors.New("data directory is unavailable")
	}
	root, err := filepath.Abs(directory)
	if err != nil {
		return nil, err
	}
	lock, err := LockDataDirectory(root, logf)
	if err != nil {
		return nil, err
	}
	if lock == nil {
		return nil, errors.New("exclusive data directory ownership is unavailable on this platform")
	}
	return &DataDirectoryOwner{root: root, lock: lock}, nil
}

func (o *DataDirectoryOwner) Root() string {
	if o == nil {
		return ""
	}
	return o.root
}

// ValidateBossConnection binds an authorization transaction to this owner's
// app.db. The caller must retain the Boss authority pin and its SQLite write
// reservation through the dependent admission commit.
func (o *DataDirectoryOwner) ValidateBossConnection(ctx context.Context, conn *sql.Conn) error {
	if o == nil || ctx == nil || conn == nil {
		return errors.New("data directory transaction is unavailable")
	}
	if !o.mu.TryLock() {
		return ErrAgentPromptAuthorityBusy
	}
	if o.closed || o.lock == nil || !o.busy {
		o.mu.Unlock()
		return errors.New("data directory authority is not held")
	}
	root := o.root
	o.mu.Unlock()
	if err := conn.Raw(func(driverConn any) error {
		sqlite, ok := driverConn.(interface{ AutoCommit() bool })
		if !ok || sqlite.AutoCommit() {
			return errors.New("Boss authority requires a SQLite transaction")
		}
		return nil
	}); err != nil {
		return err
	}
	rows, err := conn.QueryContext(ctx, `PRAGMA database_list`)
	if err != nil {
		return err
	}
	var mainPath string
	for rows.Next() {
		var sequence int
		var name, path string
		if err = rows.Scan(&sequence, &name, &path); err != nil {
			break
		}
		if name == "main" {
			mainPath = path
		}
	}
	if err == nil {
		err = rows.Err()
	}
	closeErr := rows.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	if mainPath == "" {
		return errors.New("Boss authority requires the owned app database")
	}
	expectedPath := filepath.Join(root, "app.db")
	expected, err := os.Lstat(expectedPath)
	if err != nil {
		return fmt.Errorf("owned app database is unavailable: %w", err)
	}
	if !expected.Mode().IsRegular() {
		return errors.New("owned app database is not a regular file")
	}
	actual, err := os.Stat(mainPath)
	if err != nil {
		return fmt.Errorf("connected app database is unavailable: %w", err)
	}
	if !os.SameFile(expected, actual) {
		return errors.New("Boss authority database does not belong to the data directory")
	}
	return nil
}

// TryBossAuthority holds the process-local gate and pins the data-directory
// lock until release. Every Boss mutation must use this same owner.
func (o *DataDirectoryOwner) TryBossAuthority() (func(), error) {
	if o == nil {
		return nil, errors.New("data directory owner is unavailable")
	}
	if !o.mu.TryLock() {
		return nil, ErrDirectoryOwnerBusy
	}
	defer o.mu.Unlock()
	if o.closed || o.lock == nil || o.root == "" {
		return nil, errors.New("data directory owner is closed")
	}
	if o.busy {
		return nil, ErrDirectoryOwnerBusy
	}
	o.busy = true
	var released atomic.Bool
	return func() {
		if released.CompareAndSwap(false, true) {
			o.mu.Lock()
			o.busy = false
			o.mu.Unlock()
		}
	}, nil
}

// Close refuses to release the cross-process lock while a Boss operation is
// pinned. Callers must stop and join all other data-directory users first.
func (o *DataDirectoryOwner) Close() error {
	if o == nil {
		return nil
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.closed {
		return nil
	}
	if o.busy {
		return ErrDirectoryOwnerBusy
	}
	o.closed = true
	if o.lock != nil {
		return o.lock.Close()
	}
	return nil
}
