//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
)

func readPolicy(root string) (resourcePolicy, error) {
	data, err := os.ReadFile(filepath.Join(root, "policy.json"))
	if errors.Is(err, os.ErrNotExist) {
		return resourcePolicy{ResidentDevices: 1, NativeBuilds: 1, DesktopInput: 1}, nil
	}
	if err != nil {
		return resourcePolicy{}, err
	}
	if _, err = object(data, policySchema, true); err != nil {
		return resourcePolicy{}, fmt.Errorf("invalid broker policy (left intact): %w", err)
	}
	var policy resourcePolicy
	if err = json.Unmarshal(data, &policy); err != nil {
		return resourcePolicy{}, err
	}
	return policy, nil
}

// Policy reads the host policy under the shared Rust-compatible authority
// lock. It does not observe devices or reconcile or write the ledger.
func (b *Broker) Policy() (ResourcePolicy, error) {
	if b == nil || b.root == "" {
		return ResourcePolicy{}, errors.New("broker is not initialized")
	}
	lock, err := lockFile(b.root, "authority.lock")
	if err != nil {
		return ResourcePolicy{}, err
	}
	defer lock.Close()
	return readPolicy(b.root)
}

// SetPolicy commits the desired host policy under the broker authority lock.
// A returned error after rename has an uncertain durable outcome and requires
// a fresh read before the caller acts on it.
func (b *Broker) SetPolicy(policy ResourcePolicy) error {
	if b == nil || b.root == "" {
		return errors.New("broker is not initialized")
	}
	lock, err := lockFile(b.root, "authority.lock")
	if err != nil {
		return err
	}
	defer lock.Close()
	return writePolicy(b.root, lock, policy)
}

// ReconcilePolicy updates a valid, different host policy without touching the
// reservation ledger. Invalid policy files are left intact. The comparison
// and replacement share the authority lock with Rust and Go broker operations.
func (b *Broker) ReconcilePolicy(desired ResourcePolicy) (bool, error) {
	if b == nil || b.root == "" {
		return false, errors.New("broker is not initialized")
	}
	lock, err := lockFile(b.root, "authority.lock")
	if err != nil {
		return false, err
	}
	defer lock.Close()
	current, err := readPolicy(b.root)
	if err != nil {
		return false, err
	}
	if current == desired {
		return false, nil
	}
	if err = writePolicy(b.root, lock, desired); err != nil {
		return false, err
	}
	return true, nil
}

func writePolicy(root string, lock *os.File, policy ResourcePolicy) error {
	data, err := json.Marshal(policy)
	if err != nil {
		return err
	}
	next := filepath.Join(root, "policy.next")
	file, err := os.OpenFile(next, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0700)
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
	if err = os.Rename(next, filepath.Join(root, "policy.json")); err != nil {
		return err
	}
	return (&lockedLedger{root: root, lock: lock}).syncDirectory()
}
