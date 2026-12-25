package storage

import (
	"context"
	"database/sql"
	"errors"
	"io"
	"net"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// reserveAgentSteerCompatibilityOwner persists a fresh identity before the
// host can be armed. A different database cannot release this host fence just
// because it sees no local intents.
type agentSteerCompatibilityOwner struct {
	id       string
	revision uint64
}

type agentSteerFenceAdvance func(context.Context, *sql.Conn, string) error

func (m *StableRuntimeManager) reserveAgentSteerCompatibilityOwner(ctx context.Context, controller *runtimeipc.SharedController) (agentSteerCompatibilityOwner, error) {
	var result agentSteerCompatibilityOwner
	if !m.live.writeMu.TryLock() {
		return result, errAgentPromptGateBusy
	}
	defer m.live.writeMu.Unlock()
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return result, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return result, err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_compatibility (namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, owner TEXT NOT NULL, revision TEXT NOT NULL DEFAULT '0', PRIMARY KEY(namespace,runtime_instance))`); err != nil {
		return result, err
	}
	var hasRevision bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM pragma_table_info('go_stable_agent_steer_compatibility') WHERE name='revision')`).Scan(&hasRevision); err != nil {
		return result, err
	}
	if !hasRevision {
		if _, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_agent_steer_compatibility ADD COLUMN revision TEXT NOT NULL DEFAULT '0'`); err != nil {
			return result, err
		}
	}
	namespace, instance := controller.Identity()
	var owner, revision string
	err = conn.QueryRowContext(ctx, `SELECT owner,revision FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=?`, namespace, instance).Scan(&owner, &revision)
	if errors.Is(err, sql.ErrNoRows) {
		owner, err = attachmentID()
		if err != nil {
			return result, err
		}
		var before, after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
			return result, err
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_compatibility(namespace,runtime_instance,owner) VALUES(?,?,?)`, namespace, instance, owner); err != nil {
			return result, err
		}
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-before != 1 {
			return result, errors.New("agent steer compatibility owner had unexpected write effects")
		}
		revision = "0"
	} else if err != nil {
		return result, err
	}
	normal, err := wireuuid.Normalize(owner)
	if err != nil || normal != owner || owner == "00000000-0000-0000-0000-000000000000" {
		return result, errors.New("agent steer compatibility owner changed")
	}
	parsed, err := strconv.ParseUint(revision, 10, 64)
	if err != nil || strconv.FormatUint(parsed, 10) != revision {
		return result, errors.New("agent steer compatibility revision changed")
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return result, err
	}
	return agentSteerCompatibilityOwner{id: owner, revision: parsed}, nil
}

// withAgentSteerCompatibilityFenceUnderControl arms the host before any
// steer can be prepared. The caller holds the controller ingress gate.
// A failed or ambiguous arm never permits the work to run.
func (m *StableRuntimeManager) withAgentSteerCompatibilityFenceUnderControl(ctx context.Context, controller *runtimeipc.SharedController, work func(agentSteerFenceAdvance) error) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || work == nil {
		return errors.New("agent steer compatibility fencing is unavailable")
	}
	armCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	owner, err := m.reserveAgentSteerCompatibilityOwner(armCtx, controller)
	if err != nil {
		cancel()
		return err
	}
	err = controller.SetCompatibilityFenceUnderControl(armCtx, true, owner.id, owner.revision)
	cancel()
	if err != nil {
		return err
	}
	err = work(func(ctx context.Context, conn *sql.Conn, requestID string) error {
		return advanceAgentSteerCompatibilityFence(ctx, conn, controller, owner.id, requestID)
	})
	releaseErr := m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, controller)
	if err != nil {
		return err
	}
	if releaseErr != nil {
		var network net.Error
		var host *runtimeipc.HostError
		if ctx.Err() != nil || errors.As(releaseErr, &network) || errors.Is(releaseErr, io.EOF) || errors.Is(releaseErr, io.ErrUnexpectedEOF) || (errors.As(releaseErr, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unauthorized")) {
			return releaseErr
		}
		return errAgentPromptGateBusy
	}
	return nil
}

// The caller retains its write transaction until the steer intent commits.
// A host advance followed by a failed commit intentionally leaves the host
// ahead, preventing a stale copy of this database from releasing the fence.
func advanceAgentSteerCompatibilityFence(ctx context.Context, conn *sql.Conn, controller *runtimeipc.SharedController, owner, requestID string) error {
	normal, err := wireuuid.Normalize(requestID)
	if err != nil || normal != requestID || requestID == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid agent steer compatibility request")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_compatibility_intents (request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, owner TEXT NOT NULL, revision TEXT NOT NULL, UNIQUE(namespace,runtime_instance,owner,revision))`); err != nil {
		return err
	}
	namespace, instance := controller.Identity()
	var revision string
	if err := conn.QueryRowContext(ctx, `SELECT revision FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=? AND owner=?`, namespace, instance, owner).Scan(&revision); err != nil {
		return err
	}
	current, err := strconv.ParseUint(revision, 10, 64)
	if err != nil || strconv.FormatUint(current, 10) != revision {
		return errors.New("agent steer compatibility revision changed")
	}
	bounded, cancel := context.WithTimeout(ctx, 5*time.Second)
	next, err := controller.AdvanceCompatibilityFenceUnderControl(bounded, owner, current)
	cancel()
	if err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_compatibility SET revision=? WHERE namespace=? AND runtime_instance=? AND owner=? AND revision=?`, strconv.FormatUint(next, 10), namespace, instance, owner, revision)
	if err != nil {
		return err
	}
	if n, e := result.RowsAffected(); e != nil || n != 1 {
		return errors.New("agent steer compatibility revision changed")
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_compatibility_intents(request_id,namespace,runtime_instance,owner,revision) VALUES(?,?,?,?,?)`, requestID, namespace, instance, owner, strconv.FormatUint(next, 10))
	return err
}

func validateAgentSteerCompatibilityBinding(ctx context.Context, conn *sql.Conn, controller *runtimeipc.SharedController, requestID string) error {
	namespace, instance := controller.Identity()
	var storedRevision, ownerRevision string
	err := conn.QueryRowContext(ctx, `SELECT b.revision,o.revision FROM go_stable_agent_steer_compatibility_intents b JOIN go_stable_agent_steer_compatibility o ON o.namespace=b.namespace AND o.runtime_instance=b.runtime_instance AND o.owner=b.owner JOIN go_stable_agent_steer_intents i ON i.request_id=b.request_id AND i.namespace=b.namespace AND i.runtime_instance=b.runtime_instance WHERE b.request_id=? AND b.namespace=? AND b.runtime_instance=?`, requestID, namespace, instance).Scan(&storedRevision, &ownerRevision)
	if err != nil {
		return errors.New("agent steer compatibility binding is unavailable")
	}
	bound, err := strconv.ParseUint(storedRevision, 10, 64)
	if err != nil || bound == 0 || strconv.FormatUint(bound, 10) != storedRevision {
		return errors.New("agent steer compatibility binding changed")
	}
	current, err := strconv.ParseUint(ownerRevision, 10, 64)
	if err != nil || strconv.FormatUint(current, 10) != ownerRevision || bound > current {
		return errors.New("agent steer compatibility binding changed")
	}
	return nil
}

// Recovery must prove that the host is still fenced at the exact local
// revision before it acts on a previously admitted request.
func (m *StableRuntimeManager) armExistingAgentSteerFenceUnderControl(ctx context.Context, controller *runtimeipc.SharedController) error {
	namespace, instance := controller.Identity()
	var owner, revision string
	if err := m.live.db.QueryRowContext(ctx, `SELECT owner,revision FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=?`, namespace, instance).Scan(&owner, &revision); err != nil {
		return err
	}
	current, err := strconv.ParseUint(revision, 10, 64)
	if err != nil || strconv.FormatUint(current, 10) != revision {
		return errors.New("agent steer compatibility revision changed")
	}
	bounded, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	return controller.SetCompatibilityFenceUnderControl(bounded, true, owner, current)
}

// The ingress gate serializes new preparations, while the SQLite writer
// reservation prevents another process from adding an intent between the
// all-host check and the host release. An ambiguous release is safe because
// no unresolved intent existed while both gates were held.
func (m *StableRuntimeManager) releaseAgentSteerCompatibilityFenceUnderControl(ctx context.Context, controller *runtimeipc.SharedController) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil {
		return errors.New("agent steer compatibility release is unavailable")
	}
	if !controller.CompatibilityFenceMayBeArmed() {
		return nil
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if !m.live.writeMu.TryLock() {
		return errAgentPromptGateBusy
	}
	defer m.live.writeMu.Unlock()
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	namespace, instance := controller.Identity()
	var table bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_compatibility')`).Scan(&table); err != nil || !table {
		return errAgentPromptGateBusy
	}
	var owner, revision string
	if err = conn.QueryRowContext(ctx, `SELECT owner,revision FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=?`, namespace, instance).Scan(&owner, &revision); err != nil {
		return errAgentPromptGateBusy
	}
	normal, err := wireuuid.Normalize(owner)
	if err != nil || normal != owner || owner == "00000000-0000-0000-0000-000000000000" {
		return errors.New("agent steer compatibility owner changed")
	}
	current, err := strconv.ParseUint(revision, 10, 64)
	if err != nil || strconv.FormatUint(current, 10) != revision {
		return errors.New("agent steer compatibility revision changed")
	}
	var bindingsTable bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_compatibility_intents')`).Scan(&bindingsTable); err != nil {
		return err
	}
	var bindingCount uint64
	if bindingsTable {
		var foreign bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_compatibility_intents WHERE namespace=? AND runtime_instance=? AND owner!=?)`, namespace, instance, owner).Scan(&foreign); err != nil || foreign {
			return errors.New("agent steer compatibility owner changed")
		}
		rows, e := conn.QueryContext(ctx, `SELECT b.revision,EXISTS(SELECT 1 FROM go_stable_agent_steer_intents i WHERE i.request_id=b.request_id AND i.namespace=b.namespace AND i.runtime_instance=b.runtime_instance) FROM go_stable_agent_steer_compatibility_intents b WHERE b.namespace=? AND b.runtime_instance=? AND b.owner=?`, namespace, instance, owner)
		if e != nil {
			return e
		}
		seen := make(map[uint64]struct{})
		for rows.Next() {
			var value string
			var matched bool
			if e = rows.Scan(&value, &matched); e != nil {
				rows.Close()
				return e
			}
			n, parseErr := strconv.ParseUint(value, 10, 64)
			if parseErr != nil || n == 0 || n > current || strconv.FormatUint(n, 10) != value || !matched {
				rows.Close()
				return errors.New("agent steer compatibility binding changed")
			}
			if _, duplicate := seen[n]; duplicate {
				rows.Close()
				return errors.New("agent steer compatibility revision was reused")
			}
			seen[n] = struct{}{}
			bindingCount++
		}
		e = rows.Err()
		_ = rows.Close()
		if e != nil {
			return e
		}
	}
	if bindingCount != current {
		return errors.New("agent steer compatibility revision history is incomplete")
	}
	pending, err := hasUnreportedAgentSteerForHost(ctx, conn, namespace, instance)
	if err != nil || pending {
		return err
	}
	if err = controller.SetCompatibilityFenceUnderControl(ctx, false, owner, current); err != nil {
		return err
	}
	var before, after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return err
	}
	if bindingsTable {
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_agent_steer_compatibility_intents WHERE namespace=? AND runtime_instance=? AND owner=?`, namespace, instance, owner); err != nil {
			return err
		}
	}
	deleteResult, err := conn.ExecContext(ctx, `DELETE FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=? AND owner=? AND revision=?`, namespace, instance, owner, revision)
	if err != nil {
		return err
	}
	if n, e := deleteResult.RowsAffected(); e != nil || n != 1 {
		return errors.New("agent steer compatibility owner changed")
	}
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-before < 0 || uint64(after-before) != bindingCount+1 {
		return errors.New("agent steer compatibility release had unexpected write effects")
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return err
	}
	controller.MarkCompatibilityFenceClearUnderControl()
	return nil
}
