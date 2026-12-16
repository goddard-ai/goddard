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

// lockedLedger preserves raw fields written by other daemon versions. Broker
// operations must still reconcile liveness before changing reservations.
type lockedLedger struct {
	root   string
	lock   *os.File
	fields map[string]json.RawMessage
	policy resourcePolicy
}

func lockFile(root, name string) (_ *os.File, err error) {
	if err = os.MkdirAll(root, 0700); err != nil {
		return nil, err
	}
	lock, err := os.OpenFile(filepath.Join(root, name), os.O_CREATE|os.O_RDWR, 0700)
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
	return lock, nil
}

func openLedger(root string) (_ *lockedLedger, err error) {
	lock, err := lockFile(root, "authority.lock")
	if err != nil {
		return nil, err
	}
	defer func() {
		if err != nil {
			_ = lock.Close()
		}
	}()
	ledger := &lockedLedger{root: root, lock: lock}
	data, err := os.ReadFile(filepath.Join(root, "state.json"))
	if errors.Is(err, os.ErrNotExist) {
		ledger.fields = map[string]json.RawMessage{"reservations": json.RawMessage("[]")}
	} else if err != nil {
		return nil, err
	} else if ledger.fields, err = object(data, ledgerSchema, false); err != nil {
		return nil, fmt.Errorf("invalid broker ledger (left intact): %w", err)
	}
	data, err = os.ReadFile(filepath.Join(root, "policy.json"))
	if errors.Is(err, os.ErrNotExist) {
		ledger.policy = resourcePolicy{ResidentDevices: 1, NativeBuilds: 1, DesktopInput: 1}
	} else if err != nil {
		return nil, err
	} else {
		if _, err = object(data, policySchema, true); err != nil {
			return nil, fmt.Errorf("invalid broker policy (left intact): %w", err)
		}
		if err = json.Unmarshal(data, &ledger.policy); err != nil {
			return nil, err
		}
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
	if _, err = object(data, ledgerSchema, false); err != nil {
		return fmt.Errorf("invalid broker ledger: %w", err)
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
