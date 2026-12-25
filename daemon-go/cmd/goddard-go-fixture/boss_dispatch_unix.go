//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func startFixtureBossDispatch(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, binary string, stderr io.Writer) (func(), error) {
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		return nil, err
	}
	broker, err := resourcebroker.New(filepath.Join(owner.Root(), "fixture-resource-broker"))
	if err != nil {
		return nil, err
	}
	type ticketOptions struct {
		Provider, Model, Project string
		ReasoningEffort          *string
	}
	checkTicket := func(raw json.RawMessage) (*ticketOptions, error) {
		var record struct{ Ticket *ticketOptions }
		if err := json.Unmarshal(raw, &record); err != nil {
			return nil, err
		}
		if record.Ticket == nil || (record.Ticket.Provider != "codex" && record.Ticket.Provider != "devin") {
			return nil, errors.New("fixture Boss ticket provider is unavailable")
		}
		if _, err := fixtureBossPath(owner.Root(), record.Ticket.Project); err != nil {
			return nil, err
		}
		return record.Ticket, nil
	}
	readState := func(ctx context.Context) (json.RawMessage, error) {
		raw, _, err := boss.ReadSnapshot(ctx, db)
		return raw, err
	}
	workerCtx, stop := context.WithCancel(ctx)
	var worker *boss.QueueWorker
	wake := func() { worker.Wake() }
	summon := fixtureBossSummon(db, owner.Root(), runtime, gate, wake)
	summon.Fallback = runtime.Fallback
	type stopRecord struct {
		SessionID string
		State     string
		Cancelled bool
		Expiry    struct{ Cause string }
		Ticket    struct{ Reservation, PendingReservation string }
	}
	readStopRecords := func(raw json.RawMessage) ([]stopRecord, error) {
		var roster struct{ Employees []stopRecord }
		err := json.Unmarshal(raw, &roster)
		return roster.Employees, err
	}
	stopEmployee := func(ctx context.Context, caller, task string) error {
		if caller != "" {
			return errors.New("fixture Boss stop requires a human client")
		}
		release, err := runtime.LockBossTaskLifecycles(ctx, task)
		if err != nil {
			return err
		}
		defer release()
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		raw, err := readState(ctx)
		if err != nil {
			return err
		}
		records, err := readStopRecords(raw)
		if err != nil {
			return err
		}
		var selected *stopRecord
		for _, record := range records {
			if record.SessionID == task {
				if selected != nil {
					return errors.New("duplicate fixture Boss employee")
				}
				selected = &record
			}
		}
		if selected == nil {
			return errors.New("fixture Boss employee is unavailable")
		}
		validate := func(_ context.Context, _ *sql.Conn, _, employee json.RawMessage) error {
			_, err := checkTicket(employee)
			return err
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		if selected.State == "queued" || selected.State == "expired" {
			err = lease.StopQueuedEmployee(ctx, conn, broker, task, validate)
			return errors.Join(err, conn.Close())
		}
		employee, err := lease.BeginActiveEmployeeStop(ctx, conn, task, validate)
		if err = errors.Join(err, conn.Close()); err != nil {
			return err
		}
		var stopping stopRecord
		if err = json.Unmarshal(employee, &stopping); err != nil {
			return err
		}
		if err = runtime.StopBossProviderRuntime(ctx, task); err != nil {
			return err
		}
		for _, reservation := range []string{stopping.Ticket.Reservation, stopping.Ticket.PendingReservation} {
			if reservation != "" {
				if err = broker.CancelPrepared(task, reservation); err != nil {
					return err
				}
			}
		}
		conn, err = db.Conn(ctx)
		if err != nil {
			return err
		}
		err = lease.CompleteActiveEmployeeStop(ctx, conn, task, validate)
		return errors.Join(err, conn.Close())
	}
	control := &backend.BossControlBackend{
		Enabled:  func(context.Context) bool { return true },
		Fallback: summon,
		Stop: func(ctx context.Context, caller, task string) error {
			if err := stopEmployee(ctx, caller, task); err != nil {
				return err
			}
			wake()
			return nil
		},
		StartNow: func(ctx context.Context, caller, task string) (backend.BossSummonResult, error) {
			return fixtureBossStartNow(ctx, db, runtime, gate, wake, caller, task)
		},
	}
	runtime.Fallback = &backend.BossViewBackend{
		Enabled:  func(context.Context) bool { return true },
		Activate: func(context.Context) error { wake(); return nil },
		Snapshot: readState,
		Fallback: control,
	}
	worker, err = runtime.StartBossDispatchScheduler(workerCtx, backend.BossSchedulerConfig{
		DB: db, Gate: gate, Broker: broker,
		Select: func(ctx context.Context, candidate boss.QueuedEmployeeCandidate) (string, bool, error) {
			if _, err := checkTicket(candidate.Record); err != nil {
				return "", false, err
			}
			raw, err := readState(ctx)
			if err != nil {
				return "", false, err
			}
			chain, err := boss.FindChainBinding(raw, candidate.SessionID)
			return binary, chain != nil, err
		},
		Validate: func(_ context.Context, _ *sql.Conn, _, employee json.RawMessage) error {
			_, err := checkTicket(employee)
			return err
		},
		Settle: func(context.Context, *boss.PromptAuthorityLease, boss.QueuedDispatchResult, backend.BossPromptAcceptance, error) error {
			return nil
		},
		Reconcile: func(ctx context.Context) error {
			raw, err := readState(ctx)
			if err != nil || len(raw) == 0 {
				return err
			}
			if _, err = boss.ReconcileHostResourcePolicy(broker, raw); err != nil {
				return err
			}
			tasks, err := boss.CancelledQueuedEmployeeIDs(raw)
			if err != nil {
				return err
			}
			records, err := readStopRecords(raw)
			if err != nil {
				return err
			}
			for _, record := range records {
				if record.State == "finishing" && record.Cancelled && record.Expiry.Cause == "stopped" {
					tasks = append(tasks, record.SessionID)
				}
			}
			var stopErr error
			for _, task := range tasks {
				stopErr = errors.Join(stopErr, stopEmployee(ctx, "", task))
			}
			return stopErr
		},
		Recovery: func(ctx context.Context, candidate boss.QueuedEmployeeCandidate) (*storage.StableAdmissionOptions, *boss.ChainWorkspaceEvidence, error) {
			ticket, err := checkTicket(candidate.Record)
			if err != nil {
				return nil, nil, err
			}
			row, columns, err := runtime.Sessions.BeginSessionUpdate(ctx, candidate.SessionID)
			if err != nil {
				return nil, nil, err
			}
			if !columns.BossManaged || columns.ArchivedAt != nil {
				return nil, nil, errors.New("fixture Boss task is unavailable")
			}
			var mode string
			if err = json.Unmarshal(row["runtime_mode"], &mode); err != nil {
				return nil, nil, err
			}
			cwd := ticket.Project
			if raw := row["workspace"]; len(raw) != 0 {
				var workspace struct {
					Kind, Path string
					AdoptedBy  *string
				}
				if err := json.Unmarshal(raw, &workspace); err != nil {
					return nil, nil, err
				}
				if workspace.Kind == "worktree" && workspace.AdoptedBy == nil {
					cwd = workspace.Path
				} else if workspace.Kind != "" && workspace.Kind != "local" {
					return nil, nil, errors.New("fixture Boss workspace is unavailable")
				}
			}
			cwd, err = fixtureBossPath(owner.Root(), cwd)
			if err != nil {
				return nil, nil, err
			}
			return &storage.StableAdmissionOptions{Provider: ticket.Provider, Model: &ticket.Model, ReasoningEffort: ticket.ReasoningEffort, Mode: mode, CWD: cwd, Binary: binary,
				BossAuthorize: func(ctx context.Context, conn *sql.Conn) error {
					return owner.ValidateBossConnection(ctx, conn)
				}}, nil, nil
		},
		Finish:    func(context.Context) error { return nil },
		NextCheck: func(context.Context) time.Duration { return time.Second },
		Report:    func(err error) { fmt.Fprintln(stderr, "fixture Boss scheduler:", err) },
	})
	if err != nil {
		stop()
		return nil, err
	}
	return func() { stop(); <-worker.Done() }, nil
}

func fixtureBossPath(root, path string) (string, error) {
	if !filepath.IsAbs(path) {
		return "", errors.New("fixture Boss workspace must be absolute")
	}
	root, err := filepath.EvalSymlinks(root)
	if err != nil {
		return "", err
	}
	path, err = filepath.EvalSymlinks(path)
	if err != nil {
		return "", err
	}
	relative, err := filepath.Rel(root, path)
	if err != nil || relative == "." || relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
		return "", errors.New("fixture Boss workspace must be inside the marked data directory")
	}
	return path, nil
}

func fixtureBossStartNow(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, wake func(), caller, task string) (backend.BossSummonResult, error) {
	var result backend.BossSummonResult
	if caller != "" {
		return result, errors.New("fixture Boss start-now requires a human client")
	}
	release, err := runtime.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return result, err
	}
	defer release()
	lease, err := gate.TryObserve()
	if err != nil {
		return result, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return result, err
	}
	flagged, err := lease.ForceStartQueuedEmployee(ctx, conn, task, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil })
	if err = errors.Join(err, conn.Close()); err != nil {
		return result, err
	}
	raw, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		return result, err
	}
	result, err = fixtureSummonResult(raw, task)
	lease.Close()
	if flagged {
		wake()
	}
	return result, err
}
