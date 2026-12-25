package storage

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// ExperimentalCommitManagedBossPromptUnderControl is the cross-package Boss
// admission boundary. The caller holds the controller ingress gate and the
// current settings and Boss authority leases; mutate must validate complete
// Boss state and control rights using only certified Boss snapshot writes.
// It neither schedules a ticket nor reports the result to the host.
func (m *StableRuntimeManager) ExperimentalCommitManagedBossPromptUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest, nowMS func() uint64, mutate func(context.Context, *sql.Conn, string) (bool, error)) (json.RawMessage, bool, error) {
	if controller == nil || service == nil {
		return nil, false, errors.New("Boss prompt admission is unavailable")
	}
	return m.commitManagedBossPromptUnderControl(ctx, controller, service, source, target, request, nowMS, mutate)
}

// commitManagedBossPromptUnderControl commits an already-authorized queued
// ticket mutation and its receipt. The caller owns the controller ingress
// gate, the current settings and Boss authority leases through commit, and
// supplies a trusted mutation that validates the complete Boss state and
// control rights. The mutation may only use certified Boss snapshot writes.
// This does not schedule the ticket or report the result to the host.
func (m *StableRuntimeManager) commitManagedBossPromptUnderControl(ctx context.Context, controller agentPromptController, inspector agentPromptInspector, source, target string, request runtimeipc.ForwardedRequest, nowMS func() uint64, mutate func(context.Context, *sql.Conn, string) (bool, error)) (json.RawMessage, bool, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || inspector == nil || nowMS == nil || mutate == nil || source == target {
		return nil, false, errors.New("Boss prompt admission is unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	observed, err := inspector.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil || observed == nil {
		return nil, false, errors.New("Boss prompt host evidence is unavailable")
	}
	var outcome json.RawMessage
	var accepted bool
	err = m.withAgentPromptOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
		if recipient != nil || sender.owner != controller || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != request.Session || sender.attachment.needsAck || sender.attachment.gate.releasePending || sender.attachment.epoch != epoch || sender.attachment.row.Namespace != namespace || sender.attachment.row.RuntimeInstance != instance || sender.attachment.row.RuntimeSessionID != request.Session.SessionID || sender.attachment.row.Generation != request.Session.Generation {
			return errors.New("Boss prompt owner requires reconciliation")
		}
		conn, err := m.live.db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		var previousSync int
		if err = conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&previousSync); err != nil {
			return err
		}
		if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
			return err
		}
		defer func() {
			if _, err := conn.ExecContext(context.Background(), fmt.Sprintf("PRAGMA synchronous=%d", previousSync)); err != nil {
				_ = conn.Raw(func(any) error { return driver.ErrBadConn })
			}
		}()
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			return err
		}
		defer conn.ExecContext(context.Background(), `ROLLBACK`)
		cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sender.attachment.row, runtime: sender.ingressRuntime, epoch: epoch}}
		if err = cert.begin(ctx, conn, source, target); err != nil {
			return err
		}
		mutated := false
		outcome, accepted, err = ExperimentalBossPromptReceipt(ctx, conn, source, target, namespace, instance, epoch, request, observed, nowMS, func(context.Context, *sql.Conn) error { return nil }, func(ctx context.Context, conn *sql.Conn, prompt string) (bool, error) {
			var err error
			mutated, err = mutate(ctx, conn, prompt)
			return mutated, err
		})
		if err != nil || !accepted {
			return err
		}
		if !mutated {
			return errAgentPromptBossRecovery
		}
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil || !present {
			return errors.New("Boss prompt route fences changed")
		}
		stored, err := LoadStableLink(ctx, conn, source)
		if err != nil || stored == nil || *stored != sender.attachment.row {
			return errors.New("Boss prompt source route changed")
		}
		var invalid bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_daemon_routes WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND daemon_runtime_id=? AND controller_epoch=? AND state='invalid' AND write_fence_version=5 AND checkpoint_pending=0)`, source, namespace, instance, request.Session.SessionID, int64(request.Session.Generation), sender.ingressRuntime, fmt.Sprint(epoch)).Scan(&invalid); err != nil || !invalid {
			return errors.New("Boss prompt route was not invalidated")
		}
		_, err = conn.ExecContext(ctx, `COMMIT`)
		return err
	})
	if err != nil {
		return nil, false, err
	}
	return outcome, accepted, nil
}
