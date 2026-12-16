//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"syscall"
)

// lockedLedger is the persistence boundary only. Callers must validate the
// complete broker schema and reconcile liveness before changing reservations.
// Raw fields preserve data written by other daemon versions.
type lockedLedger struct {
	root   string
	lock   *os.File
	fields map[string]json.RawMessage
}

func openLedger(root string) (_ *lockedLedger, err error) {
	if err = os.MkdirAll(root, 0700); err != nil {
		return nil, err
	}
	lock, err := os.OpenFile(filepath.Join(root, "authority.lock"), os.O_CREATE|os.O_RDWR, 0700)
	if err != nil {
		return nil, err
	}
	defer func() {
		if err != nil {
			_ = lock.Close()
		}
	}()
	if err = lock.Chmod(0700); err != nil {
		return nil, err
	}
	for {
		err = syscall.Flock(int(lock.Fd()), syscall.LOCK_EX)
		if !errors.Is(err, syscall.EINTR) {
			break
		}
	}
	if err != nil {
		return nil, err
	}
	ledger := &lockedLedger{root: root, lock: lock}
	data, err := os.ReadFile(filepath.Join(root, "state.json"))
	if errors.Is(err, os.ErrNotExist) {
		ledger.fields = map[string]json.RawMessage{"reservations": json.RawMessage("[]")}
		return ledger, nil
	}
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(data, &ledger.fields); err != nil || ledger.fields == nil {
		return nil, errors.New("invalid broker ledger (left intact)")
	}
	var rows []json.RawMessage
	if err = json.Unmarshal(ledger.fields["reservations"], &rows); err != nil || rows == nil {
		return nil, errors.New("invalid broker reservations (left intact)")
	}
	return ledger, nil
}

// commit writes under the stable authority lock. A failed write leaves the
// previous complete state in place; after rename, sync the directory before
// allowing any caller to rely on the new state.
func (l *lockedLedger) commit() error {
	if l.lock == nil {
		return errors.New("broker authority is closed")
	}
	data, err := json.Marshal(l.fields)
	if err != nil {
		return err
	}
	path := filepath.Join(l.root, "state.next")
	file, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0700)
	if err != nil {
		return err
	}
	if err = file.Chmod(0700); err == nil {
		_, err = file.Write(data)
	}
	if err == nil {
		err = file.Sync()
	}
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	if err = os.Rename(path, filepath.Join(l.root, "state.json")); err != nil {
		return err
	}
	return l.syncDirectory()
}

func (l *lockedLedger) syncDirectory() error {
	if l.lock == nil {
		return errors.New("broker authority is closed")
	}
	dir, err := os.Open(l.root)
	if err != nil {
		return err
	}
	defer dir.Close()
	if err = dir.Sync(); err != nil {
		return fmt.Errorf("sync broker directory: %w", err)
	}
	return nil
}

func (l *lockedLedger) close() error {
	if l.lock == nil {
		return nil
	}
	err := l.lock.Close()
	l.lock = nil
	return err
}
