//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RecoverAcceptedBossDispatch confirms a dispatch whose provider receipt was
// saved before the Boss transition committed. If the daemon has no route,
// launchOptions can authorize restoration of the existing runtime. validate
// must verify the broker claim.
// If the receipt is missing, it queries the original host command. Unknown
// outcomes leave the dispatch pending.
func (b *StableRuntimeBackend) RecoverAcceptedBossDispatch(
	ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate,
	task string, evidence *boss.ChainWorkspaceEvidence, launchOptions *storage.StableAdmissionOptions,
	validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
) (boss.QueueLaunchConfirmation, error) {
	var result boss.QueueLaunchConfirmation
	if b == nil || ctx == nil || db == nil || gate == nil || validate == nil {
		return result, errors.New("Boss dispatch recovery authority is unavailable")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return result, err
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return result, err
	}
	defer release()
	lease, err := gate.TryObserve()
	if err != nil {
		return result, err
	}
	defer lease.Close()
	raw, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return result, err
	}
	identity, err := boss.DispatchRecoveryIdentity(raw, task)
	if err != nil || identity == nil {
		return result, err
	}
	result.NeedsReconciliation = true
	chain, err := boss.FindChainBinding(raw, task)
	if err != nil {
		return result, err
	}
	intent, runtime, err := readBossDispatchSubmission(ctx, db, task, *identity)
	if err != nil || intent == nil {
		return result, err
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil && launchOptions != nil {
		opts := *launchOptions
		if opts.BossAuthorize == nil {
			return result, errors.New("Boss runtime recovery requires launch authority")
		}
		authorize := opts.BossAuthorize
		opts.ValidateConfiguration = true
		opts.BossAuthorize = func(ctx context.Context, conn *sql.Conn) error {
			state, _, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			current, err := boss.DispatchRecoveryIdentity(state, task)
			if err != nil {
				return err
			}
			if current == nil || *current != *identity {
				return errors.New("Boss dispatch changed before runtime recovery")
			}
			return authorize(ctx, conn)
		}
		if runtime == "" {
			runtime, err = runtimeUUID()
			if err != nil {
				return result, err
			}
		}
		if _, err = b.startRuntime(ctx, task, runtime, opts, true); err != nil {
			return result, err
		}
		b.mu.Lock()
		route = b.routes[task]
		b.mu.Unlock()
	}
	if route == nil {
		return result, nil
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	if !current {
		return result, nil
	}
	// ACP may confirm the original command after dispatch returns. Refresh
	// its receipt on the normal scheduler tick without resending the prompt.
	if intent.Phase == "attempting" && (intent.Receipt == nil || pendingBossReceipt(*intent.Receipt, intent.Submission.SubmitCommandID)) {
		reconciler, ok := route.owner.(interface {
			ReconcileSubmission(context.Context, string) (*storage.StableSubmissionIntent, error)
		})
		if !ok {
			return result, nil
		}
		intent, err = reconciler.ReconcileSubmission(ctx, intent.Submission.SubmitCommandID)
		if err != nil {
			return result, err
		}
	}
	if intent == nil || intent.Receipt == nil || !acceptedBossReceipt(*intent.Receipt, intent.Submission.SubmitCommandID) {
		return result, nil
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return result, err
	}
	defer conn.Close()
	accepted := BossPromptAcceptance{Task: task, Runtime: runtime, Command: intent.Submission.SubmitCommandID, Message: intent.Submission.MessageID, Turn: intent.Submission.ProductTurnID, Receipt: *intent.Receipt, Dispatch: *identity}
	return lease.ConfirmQueuedLaunch(ctx, conn, task, identity.Generation, chain, evidence, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		if err := boss.VerifyDispatchRecoveryTicket(employee, *identity); err != nil {
			return err
		}
		if err := accepted.VerifyInTransaction(ctx, conn); err != nil {
			return err
		}
		return validate(ctx, conn, state, employee)
	})
}

func readBossDispatchSubmission(ctx context.Context, db *sql.DB, task string, identity storage.BossDispatchIdentity) (*storage.StableSubmissionIntent, string, error) {
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, "", err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN`); err != nil {
		return nil, "", err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	intent, err := storage.FindBossDispatchSubmission(ctx, conn, task, identity)
	if err != nil || intent == nil {
		return nil, "", err
	}
	runtime, err := storage.LoadActiveDaemonRouteInTransaction(ctx, conn, task)
	return intent, runtime, err
}
