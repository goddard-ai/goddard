package runtimeipc

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CommandConnection is an authenticated controller stream. A redial must not
// acquire a new control epoch: all tasks sharing that lease would be fenced.
type CommandConnection interface {
	Execute(context.Context, ActionEnvelope) (CommandReceipt, error)
	Command(context.Context, string) (*CommandReceipt, error)
	Close() error
}
type ControllerRedial func(context.Context) (CommandConnection, Hello, error)

func isSteerAction(action json.RawMessage) bool {
	var kind struct {
		Op string `json:"op"`
	}
	return json.Unmarshal(action, &kind) == nil && kind.Op == "steer"
}

// executeOnce treats every error or malformed reply after send as uncertain,
// without invoking a redial or issuing a second action. A host can report a
// persistence error after it has already routed the action to the provider.
func executeOnce(ctx context.Context, connection CommandConnection, envelope ActionEnvelope) (CommandReceipt, error) {
	if err := ctx.Err(); err != nil {
		return CommandReceipt{}, err
	}
	receipt, err := connection.Execute(ctx, cloneActionEnvelope(envelope))
	if err == nil {
		receipt, err = verifyRecoveryReceipt(receipt, envelope.CommandID)
		if err == nil {
			return receipt, nil
		}
	}
	return CommandReceipt{}, &CommandOutcomeUnknown{CommandID: envelope.CommandID, Cause: err}
}

// CommandOutcomeUnknown means the action may have reached the host, and no
// authoritative receipt was obtained. The caller must retain its command ID
// and exact action and reconcile before accepting a second decision.
type CommandOutcomeUnknown struct {
	CommandID string
	Cause     error
}

func (e *CommandOutcomeUnknown) Error() string {
	return fmt.Sprintf("runtime command %s outcome requires reconciliation: %v", e.CommandID, e.Cause)
}
func (e *CommandOutcomeUnknown) Unwrap() error { return e.Cause }

// ExecuteWithRecovery sends an action once, then on transport/protocol failure
// reconnects to the same runtime and queries its recorded command identity.
// Only when the host returns no retained receipt does it retry the exact same
// envelope, whose epoch and retry window the host fences. The caller must use
// an identity unique to this exact action and retain it through recovery.
func ExecuteWithRecovery(ctx context.Context, initial CommandConnection, redial ControllerRedial, envelope ActionEnvelope) (CommandReceipt, error) {
	var empty CommandReceipt
	if isSteerAction(envelope.Action) {
		return empty, errors.New("steer requires single-attempt execution")
	}
	if initial == nil || redial == nil {
		return empty, errors.New("runtime command recovery is not initialized")
	}
	command, err := wireuuid.Normalize(envelope.CommandID)
	if err != nil {
		return empty, err
	}
	instance, err := wireuuid.Normalize(envelope.RuntimeInstance)
	if err != nil {
		return empty, err
	}
	if !json.Valid(envelope.Action) {
		return empty, errors.New("invalid runtime command action")
	}
	if err = ctx.Err(); err != nil {
		return empty, err
	}
	frozen := envelope
	frozen.Action = append(json.RawMessage(nil), envelope.Action...)
	if envelope.Session != nil {
		session := *envelope.Session
		frozen.Session = &session
	}
	receipt, err := initial.Execute(ctx, cloneActionEnvelope(frozen))
	if err == nil {
		receipt, err = verifyRecoveryReceipt(receipt, command)
		if err == nil {
			return receipt, nil
		}
	}
	var host *HostError
	if errors.As(err, &host) {
		return empty, err
	}
	unknown := func(cause error) (CommandReceipt, error) {
		return empty, &CommandOutcomeUnknown{CommandID: command, Cause: cause}
	}
	if ctx.Err() != nil {
		return unknown(ctx.Err())
	}
	connection, hello, err := redial(ctx)
	if err != nil {
		return unknown(err)
	}
	if connection == nil {
		return unknown(errors.New("runtime reconnect returned no connection"))
	}
	defer connection.Close()
	actual, err := wireuuid.Normalize(hello.RuntimeInstance)
	if err != nil || actual != instance || hello.Namespace != frozen.Namespace {
		return unknown(errors.New("runtime identity changed during command recovery"))
	}
	found, err := connection.Command(ctx, command)
	if err != nil {
		return unknown(err)
	}
	if found != nil {
		receipt, err = verifyRecoveryReceipt(*found, command)
		if err != nil {
			return unknown(err)
		}
		return receipt, nil
	}
	receipt, err = connection.Execute(ctx, cloneActionEnvelope(frozen))
	if err != nil {
		return unknown(err)
	}
	receipt, err = verifyRecoveryReceipt(receipt, command)
	if err != nil {
		return unknown(err)
	}
	return receipt, nil
}

func cloneActionEnvelope(value ActionEnvelope) ActionEnvelope {
	value.Action = append(json.RawMessage(nil), value.Action...)
	if value.Session != nil {
		session := *value.Session
		value.Session = &session
	}
	return value
}

func verifyRecoveryReceipt(receipt CommandReceipt, command string) (CommandReceipt, error) {
	id, err := wireuuid.Normalize(receipt.CommandID)
	var state struct {
		State string `json:"state"`
	}
	if err != nil || id != command || json.Unmarshal(receipt.Disposition, &state) != nil || state.State == "" {
		return CommandReceipt{}, errors.New("invalid recovered runtime receipt")
	}
	return receipt, nil
}
