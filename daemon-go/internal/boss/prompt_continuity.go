package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"os"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var ErrCoordinatorUnavailable = errors.New("Boss coordinator is unavailable")

// PromptContinuity is a validated, immutable observation of the supported
// continuity ledger shapes. It is not ownership of the corresponding file.
type PromptContinuity struct {
	predecessor, successor string
}

func continuityObject(data []byte) (map[string]json.RawMessage, error) {
	if !utf8.Valid(data) || !wirejson.ValidSurrogates(data) {
		return nil, errors.New("invalid Boss continuity text")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	if token, err := decoder.Token(); err != nil || token != json.Delim('{') {
		return nil, errors.New("invalid Boss continuity object")
	}
	fields := make(map[string]json.RawMessage)
	for decoder.More() {
		token, err := decoder.Token()
		if err != nil {
			return nil, err
		}
		name, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid Boss continuity field")
		}
		if _, duplicate := fields[name]; duplicate {
			return nil, errors.New("duplicate Boss continuity field")
		}
		var value json.RawMessage
		if err = decoder.Decode(&value); err != nil {
			return nil, err
		}
		fields[name] = value
	}
	if _, err := decoder.Token(); err != nil {
		return nil, err
	}
	var extra any
	if err := decoder.Decode(&extra); err != io.EOF {
		return nil, errors.New("trailing Boss continuity data")
	}
	return fields, nil
}

// LoadPromptContinuity validates the Rust ledger's record shapes and delivery
// bindings. Callers must hold the Boss operation gate across this read and the
// dependent SQLite transaction.
func LoadPromptContinuity(path string) (*PromptContinuity, error) {
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return &PromptContinuity{}, nil
	}
	if err != nil {
		return nil, err
	}
	object, err := continuityObject(data)
	if err != nil {
		return nil, errors.New("invalid Boss continuity ledger")
	}
	if err := validateContinuityCoordinatorRecords(object); err != nil {
		return nil, err
	}
	if err := validateContinuityDeliveries(object); err != nil {
		return nil, err
	}
	if err := validateContinuityMetadata(object); err != nil {
		return nil, err
	}
	result := &PromptContinuity{}
	if raw := bytes.TrimSpace(object["frozenCoordinator"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		fields, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		var predecessor, successor *string
		var generation *uint64
		if json.Unmarshal(fields["predecessor"], &predecessor) != nil || json.Unmarshal(fields["successor"], &successor) != nil || json.Unmarshal(fields["generation"], &generation) != nil || predecessor == nil || successor == nil || generation == nil {
			return nil, errors.New("invalid Boss coordinator freeze")
		}
		if raw := bytes.TrimSpace(fields["package"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			if err := validateCoordinatorPackage(raw); err != nil {
				return nil, err
			}
		}
		if result.predecessor, err = wireuuid.Normalize(*predecessor); err != nil {
			return nil, err
		}
		if result.successor, err = wireuuid.Normalize(*successor); err != nil {
			return nil, err
		}
	}
	return result, nil
}

// EnsurePromptCoordinatorAvailableInTransaction checks a Boss principal's
// session and transition fences. It does not grant prompt authority. The
// caller must hold the Boss operation gate and SQLite write reservation from
// the journal and continuity reads through its eventual admission commit.
func EnsurePromptCoordinatorAvailableInTransaction(ctx context.Context, conn *sql.Conn, journal *PromptRotationJournal, continuity *PromptContinuity, session string) error {
	if conn == nil || journal == nil || continuity == nil {
		return errors.New("Boss coordinator evidence is unavailable")
	}
	if !journal.coordinatorCheckSafe {
		return ErrCoordinatorUnavailable
	}
	var err error
	if session, err = wireuuid.Normalize(session); err != nil {
		return err
	}
	role, _, err := ReadPromptRolesInTransaction(ctx, conn, session, session)
	if err != nil {
		return err
	}
	if !role.BossPrincipal() {
		return ErrCoordinatorUnavailable
	}
	fenced, err := promptBossChatFenced(ctx, conn, journal, session, role)
	if err != nil {
		return err
	}
	if fenced || journal.pendingOld == session || journal.pendingNew == session || continuity.predecessor == session || continuity.successor == session {
		return ErrCoordinatorUnavailable
	}
	var archived sql.NullInt64
	if err = conn.QueryRowContext(ctx, `SELECT archived_at FROM sessions WHERE id=?`, session).Scan(&archived); errors.Is(err, sql.ErrNoRows) {
		return ErrCoordinatorUnavailable
	} else if err != nil {
		return err
	}
	if archived.Valid {
		return ErrCoordinatorUnavailable
	}
	return nil
}
