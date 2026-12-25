//go:build darwin || linux

package boss

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
)

// ImportLegacyRoster imports the manifest and its referenced history once.
// The original files are retained for rollback. SQLite takes precedence after
// the coordinator commits.
func (l *PromptAuthorityLease) ImportLegacyRoster(ctx context.Context, conn *sql.Conn, root string) error {
	if l == nil || conn == nil {
		return errors.New("Boss import authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return errors.New("Boss import authority is busy")
	}
	defer l.mu.RUnlock()
	if l.closed {
		return errors.New("Boss authority lease is closed")
	}
	// Read off the SQLite writer transaction. The daemon directory owner and
	// authority lease fence cooperating writers throughout the operation.
	current, _, err := readSnapshot(ctx, conn)
	if err != nil || len(current) != 0 {
		return err
	}
	raw, err := readLegacyRoster(root)
	if err != nil || len(raw) == 0 {
		return err
	}
	next, err := encodeSnapshot(raw)
	if err != nil {
		return err
	}
	return queueAttemptTransaction(ctx, conn, func() error {
		if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
			return err
		}
		_, err := saveSnapshotUnderTransaction(ctx, conn, nil, next, nil, true)
		return err
	})
}

func readLegacyRoster(root string) (json.RawMessage, error) {
	raw, err := os.ReadFile(filepath.Join(root, "boss.json"))
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return nil, err
	}
	if _, err := continuityUUID(identity, "id"); err != nil {
		return nil, err
	}
	if _, err := continuityArray(state, "employees"); err != nil || !continuityPresent(state["employees"]) {
		return nil, errors.New("legacy Boss employee roster is unavailable")
	}
	if bundles, exists := state["bundles"]; exists {
		if _, duplicate := state["deliverables"]; duplicate {
			return nil, errors.New("Boss deliverables have two sources")
		}
		state["deliverables"] = bundles
		delete(state, "bundles")
	}
	if continuityPresent(state["retiredHistory"]) {
		ref, err := continuityObject(state["retiredHistory"])
		if err != nil {
			return nil, err
		}
		slot, err := continuityRequired[uint8](ref, "slot")
		if err != nil || slot > 1 {
			return nil, errors.New("invalid Boss employee history slot")
		}
		digest, err := continuityRequired[string](ref, "digest")
		if err != nil {
			return nil, err
		}
		inline, err := continuityArray(state, "retiredEmployees")
		if err != nil {
			return nil, err
		}
		if len(inline) != 0 {
			return nil, errors.New("Boss employee history has two sources")
		}
		history, err := os.ReadFile(filepath.Join(root, fmt.Sprintf("retired-employees-%d.json", slot)))
		if err != nil {
			return nil, fmt.Errorf("reading Boss employee history: %w", err)
		}
		sum := sha256.Sum256(history)
		if hex.EncodeToString(sum[:]) != digest {
			return nil, errors.New("Boss employee history digest mismatch")
		}
		var entries []json.RawMessage
		if err := json.Unmarshal(history, &entries); err != nil || entries == nil {
			return nil, errors.New("invalid Boss employee history")
		}
		state["retiredEmployees"] = history
	}
	delete(state, "retiredHistory")
	return json.Marshal(state)
}
