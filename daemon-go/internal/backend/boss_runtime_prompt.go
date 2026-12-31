package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func pendingBossReceipt(receipt runtimeipc.CommandReceipt, command string) bool {
	var result struct{ State string }
	return command != "" && receipt.CommandID == command && json.Unmarshal(receipt.Disposition, &result) == nil &&
		(result.State == "uncertain" || result.State == "dispatchAttempted" || result.State == "recorded")
}

type bossDispatchPrompter interface {
	SubmitBossDispatchPrompt(context.Context, storage.SubmittedPrompt, storage.StableSubmission, uint64, uint64, func(), func(context.Context, *sql.Conn) error) (runtimeipc.CommandReceipt, error)
}

// BossPromptAcceptance identifies the provider receipt for one dispatch.
type BossPromptAcceptance struct {
	Task, Runtime, Command, Message, Turn string
	Receipt                               runtimeipc.CommandReceipt
	Dispatch                              storage.BossDispatchIdentity
}

// SubmitBossDispatchPrompt submits the actual provider turn on a bound runtime.
// The scheduler owns its lifecycle gate and must reconcile errors using the
// returned command identity before attempting another submission.
func (b *StableRuntimeBackend) SubmitBossDispatchPrompt(ctx context.Context, task, runtime, prompt, supervisor string, identity storage.BossDispatchIdentity, authorize func(context.Context, *sql.Conn) error) (BossPromptAcceptance, error) {
	var result BossPromptAcceptance
	if b.Hub == nil || authorize == nil {
		return result, errors.New("Boss runtime prompt delivery is unavailable")
	}
	var err error
	for _, value := range []*string{&task, &runtime, &supervisor} {
		*value, err = wireuuid.Normalize(*value)
		if err != nil {
			return result, err
		}
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return result, errors.New("Boss runtime is unavailable")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	owner, ok := route.owner.(bossDispatchPrompter)
	if !current || !ok {
		return result, errors.New("Boss runtime prompt owner is unavailable")
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	input := storage.SubmittedPrompt{Message: prompt, SentByTask: &supervisor}
	delivery := storage.StableSubmission{Input: prompt, BossDispatch: &identity}
	if b.Start != nil && b.Start.EmployeePrompt != nil {
		launch := boss.EmployeeLaunch{Runtime: runtime, Workspace: route.cwd, Brief: prompt}
		if agent, ok := route.owner.(interface{ AgentProvisioned() bool }); ok {
			launch.Provisioned = agent.AgentProvisioned()
		}
		prefix, validate, err := b.Start.EmployeePrompt(ctx, task, supervisor, identity.Generation, &launch)
		if err != nil {
			return result, err
		}
		route.observePlan = launch.ObservePlan
		input.Hidden = launch.Hidden
		if launch.VisibleBrief != "" {
			input.Message = launch.VisibleBrief
		}
		delivery.Input = prefix + prompt
		ticket := authorize
		authorize = func(ctx context.Context, conn *sql.Conn) error {
			if err := ticket(ctx, conn); err != nil {
				return err
			}
			return validate(ctx, conn)
		}
	}
	for _, id := range []*string{&input.MessageID, &input.TurnID, &delivery.DeliveryID, &delivery.RuntimeTurnID, &delivery.PermitCommandID, &delivery.SubmitCommandID} {
		*id, err = newID()
		if err != nil {
			return result, err
		}
		*id, err = wireuuid.Normalize(*id)
		if err != nil {
			return result, err
		}
	}
	delivery.MessageID, delivery.ProductTurnID = input.MessageID, input.TurnID
	result = BossPromptAcceptance{Task: task, Runtime: runtime, Command: delivery.SubmitCommandID, Message: input.MessageID, Turn: input.TurnID, Dispatch: identity}
	payload, err := json.Marshal(map[string]any{"message": input.Message, "turnId": input.TurnID, "messageId": input.MessageID, "sentByTask": supervisor, "hidden": input.Hidden, "reportTrigger": nil, "referenceContext": nil})
	if err != nil {
		return result, err
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	result.Receipt, err = owner.SubmitBossDispatchPrompt(ctx, input, delivery, now, now*1000, func() {
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "promptSubmitted", Payload: payload}, true)
	}, authorize)
	if err != nil {
		return result, err
	}
	if !acceptedBossReceipt(result.Receipt, result.Command) {
		return result, errors.New("Boss provider acceptance was not confirmed")
	}
	return result, nil
}

// VerifyInTransaction verifies the saved receipt still belongs to the current
// attachment. The caller holds the employee lifecycle gate through commit.
func (a BossPromptAcceptance) VerifyInTransaction(ctx context.Context, conn *sql.Conn) error {
	if !acceptedBossReceipt(a.Receipt, a.Command) {
		return errors.New("Boss provider acceptance was not confirmed")
	}
	link, err := storage.LoadStableLink(ctx, conn, a.Task)
	if err != nil {
		return err
	}
	runtime, err := storage.LoadActiveDaemonRouteInTransaction(ctx, conn, a.Task)
	if err != nil {
		return err
	}
	if runtime != a.Runtime {
		return errors.New("Boss daemon runtime changed after provider acceptance")
	}
	intent, err := storage.LoadStableSubmissionIntent(ctx, conn, a.Task, a.Command)
	if err != nil {
		return err
	}
	if link == nil || intent == nil || intent.Receipt == nil || intent.RuntimeInstance != link.RuntimeInstance ||
		intent.RuntimeSessionID != link.RuntimeSessionID || intent.Generation != link.Generation ||
		intent.Submission.BossDispatch == nil || *intent.Submission.BossDispatch != a.Dispatch ||
		intent.Submission.MessageID != a.Message || intent.Submission.ProductTurnID != a.Turn ||
		!acceptedBossReceipt(*intent.Receipt, a.Command) {
		return errors.New("Boss provider receipt lost its runtime binding")
	}
	return nil
}

func acceptedBossReceipt(receipt runtimeipc.CommandReceipt, command string) bool {
	var result struct {
		State   string
		Outcome struct{ Kind string }
	}
	return command != "" && receipt.CommandID == command && json.Unmarshal(receipt.Disposition, &result) == nil &&
		(result.State == "providerAccepted" || (result.State == "terminal" && result.Outcome.Kind == "completed"))
}
