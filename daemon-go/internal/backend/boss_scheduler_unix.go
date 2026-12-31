//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// BossSchedulerConfig provides the daemon's policy and recovery hooks. Select
// resolves daemon-owned provider executables. Validate rechecks the policy
// and candidate under the lifecycle locks before admission and submission.
type BossSchedulerConfig struct {
	Enabled   func(context.Context) bool
	DB        *sql.DB
	Gate      *boss.PromptAuthorityGate
	Broker    *resourcebroker.Broker
	Select    func(context.Context, boss.QueuedEmployeeCandidate) (binary string, chain bool, err error)
	Validate  func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error
	Settle    func(context.Context, *boss.PromptAuthorityLease, boss.QueuedDispatchResult, BossPromptAcceptance, error) error
	Reconcile func(context.Context) error
	// Recovery supplies daemon-owned restart options and observed workspace
	// evidence for a dispatch that may already have reached the provider.
	Recovery  func(context.Context, boss.QueuedEmployeeCandidate) (*storage.StableAdmissionOptions, *boss.ChainWorkspaceEvidence, error)
	Finish    func(context.Context) error
	NextCheck func(context.Context) time.Duration
	Report    func(error)
}

// StartBossDispatchScheduler wires the serial queue worker to broker admission,
// managed task lifecycle, and stable provider acceptance.
func (b *StableRuntimeBackend) StartBossDispatchScheduler(ctx context.Context, cfg BossSchedulerConfig) (*boss.QueueWorker, error) {
	if b == nil || b.Sessions == nil || b.Start == nil || cfg.DB == nil || cfg.Gate == nil || cfg.Broker == nil ||
		cfg.Select == nil || cfg.Validate == nil || cfg.Settle == nil || cfg.Reconcile == nil || cfg.Finish == nil || cfg.Report == nil {
		return nil, errors.New("Boss dispatch scheduler is unavailable")
	}
	return boss.StartQueueWorker(ctx, func(ctx context.Context) error {
		leave, err := b.IdleGate.Enter()
		if err != nil {
			return nil
		}
		defer leave()
		if err := cfg.Reconcile(ctx); err != nil {
			return err
		}
		if cfg.Recovery != nil {
			return b.reconcileBossDispatches(ctx, cfg)
		}
		return nil
	}, func(ctx context.Context) (bool, error) {
		leave, err := b.IdleGate.Enter()
		if err != nil {
			return false, nil
		}
		defer leave()
		raw, _, err := boss.ReadSnapshot(ctx, cfg.DB)
		if err != nil || len(raw) == 0 {
			return false, err
		}
		queued, err := boss.QueuedEmployeeCandidates(raw)
		if err != nil || len(queued) == 0 || (cfg.Enabled != nil && !cfg.Enabled(ctx)) {
			return false, err
		}
		return cfg.Gate.RunQueuedDispatchPass(ctx, cfg.DB, b.Sessions, cfg.Broker, b.prepareBossCandidate(cfg))
	}, func(ctx context.Context) error {
		leave, err := b.IdleGate.Enter()
		if err != nil {
			return nil
		}
		defer leave()
		return cfg.Finish(ctx)
	}, cfg.NextCheck, cfg.Report)
}

func (b *StableRuntimeBackend) prepareBossCandidate(cfg BossSchedulerConfig) func(context.Context, boss.QueuedEmployeeCandidate) (*boss.QueuedDispatchSession, error) {
	return func(ctx context.Context, candidate boss.QueuedEmployeeCandidate) (*boss.QueuedDispatchSession, error) {
		// Keep a paused ticket queued without reserving resources.
		if err := b.MemoryRecovery.CheckAdmission(candidate.SessionID); err != nil {
			return nil, nil
		}
		binary, chain, err := cfg.Select(ctx, candidate)
		if err != nil {
			return nil, err
		}
		return b.PrepareSavedBossDispatch(ctx, candidate, cfg.Broker, binary, chain, cfg.Validate, cfg.Settle)
	}
}

// DispatchComposerEmployee attempts the addressed employee immediately.
// Admission still goes through the broker, including its hardware wait order.
func (b *StableRuntimeBackend) DispatchComposerEmployee(ctx context.Context, cfg BossSchedulerConfig, task string) error {
	if cfg.Enabled != nil && !cfg.Enabled(ctx) {
		return nil
	}
	raw, _, err := boss.ReadSnapshot(ctx, cfg.DB)
	if err != nil {
		return err
	}
	candidates, err := boss.QueuedEmployeeCandidates(raw)
	if err != nil {
		return err
	}
	for _, candidate := range candidates {
		if candidate.SessionID == task && candidate.HasTicket {
			_, err = cfg.Gate.DispatchQueueCandidate(ctx, cfg.DB, b.Sessions, cfg.Broker, candidate, b.prepareBossCandidate(cfg))
			return err
		}
	}
	return nil
}

func (b *StableRuntimeBackend) reconcileBossDispatches(ctx context.Context, cfg BossSchedulerConfig) error {
	raw, _, err := boss.ReadSnapshot(ctx, cfg.DB)
	if err != nil || len(raw) == 0 {
		return err
	}
	candidates, err := boss.DispatchingEmployeeCandidates(raw)
	if err != nil {
		return err
	}
	for _, candidate := range candidates {
		if err := ctx.Err(); err != nil {
			return err
		}
		if !candidate.HasTicket {
			continue
		}
		if err := b.reconcileBossDispatch(ctx, cfg, raw, candidate); err != nil {
			cfg.Report(fmt.Errorf("recover Boss dispatch %s: %w", candidate.SessionID, err))
		}
	}
	return nil
}

func (b *StableRuntimeBackend) reconcileBossDispatch(ctx context.Context, cfg BossSchedulerConfig, state json.RawMessage, candidate boss.QueuedEmployeeCandidate) error {
	request, err := boss.BuildQueuedAdmission(state, candidate.Record)
	if err != nil {
		return err
	}
	status, err := cfg.Broker.Operate(request.Session, "", resourcebroker.Operation{Action: "lease_status", ID: request.Reservation})
	if err != nil {
		return err
	}
	valid, err := resourcebroker.VerifyAdmissionStatus(status, request.Session, request.Reservation, request.Operation.Resources, request.Operation.Claim)
	if err != nil || !valid {
		return errors.Join(errors.New("Boss dispatch reservation requires reconciliation"), err)
	}
	opts, evidence, err := cfg.Recovery(ctx, candidate)
	if err != nil {
		return err
	}
	validate := func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		current, err := boss.BuildQueuedAdmission(state, employee)
		if err != nil {
			return err
		}
		var selected struct{ Ticket struct{ Reservation string } }
		if err = json.Unmarshal(employee, &selected); err != nil {
			return err
		}
		if selected.Ticket.Reservation != request.Reservation || current.Generation != request.Generation {
			return errors.New("Boss dispatch reservation changed during recovery")
		}
		valid, err := resourcebroker.VerifyAdmissionStatus(status, current.Session, current.Reservation, current.Operation.Resources, current.Operation.Claim)
		if err != nil || !valid {
			return errors.Join(errors.New("Boss dispatch reservation changed during recovery"), err)
		}
		return cfg.Validate(ctx, conn, state, employee)
	}
	result, err := b.RecoverAcceptedBossDispatch(ctx, cfg.DB, cfg.Gate, cfg.Broker, candidate, evidence, opts, validate)
	if err == nil && (result.NeedsReconciliation || result.TeardownRequired) {
		return errors.New("Boss dispatch still requires runtime reconciliation")
	}
	return err
}
