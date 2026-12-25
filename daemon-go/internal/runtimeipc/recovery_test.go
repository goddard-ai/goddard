package runtimeipc

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"testing"
)

type recoveryConnection struct {
	execute func(context.Context, ActionEnvelope) (CommandReceipt, error)
	command func(context.Context, string) (*CommandReceipt, error)
}

func (c *recoveryConnection) Execute(ctx context.Context, e ActionEnvelope) (CommandReceipt, error) {
	return c.execute(ctx, e)
}
func (c *recoveryConnection) Command(ctx context.Context, id string) (*CommandReceipt, error) {
	return c.command(ctx, id)
}
func (c *recoveryConnection) Close() error { return nil }

func TestExecuteOnceDoesNotResendAnUncertainCommand(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000001"
	env := ActionEnvelope{CommandID: id, Action: json.RawMessage(`{"op":"steer"}`)}
	for _, tc := range []struct {
		name    string
		receipt CommandReceipt
		err     error
		unknown bool
	}{
		{name: "accepted", receipt: CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}},
		{name: "lost reply", err: io.ErrUnexpectedEOF, unknown: true},
		{name: "wrong receipt", receipt: CommandReceipt{CommandID: "00000000-0000-4000-8000-000000000002", Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, unknown: true},
		{name: "host persistence failure after routing", err: &HostError{Code: "persistenceUnavailable"}, unknown: true},
		{name: "host epoch failure", err: &HostError{Code: "staleEpoch"}, unknown: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			sends := 0
			connection := &recoveryConnection{execute: func(_ context.Context, got ActionEnvelope) (CommandReceipt, error) {
				sends++
				if got.CommandID != id || string(got.Action) != string(env.Action) {
					t.Fatal("command changed")
				}
				return tc.receipt, tc.err
			}}
			_, err := executeOnce(context.Background(), connection, env)
			var unknown *CommandOutcomeUnknown
			if sends != 1 || errors.As(err, &unknown) != tc.unknown || (tc.err != nil && !tc.unknown && !errors.Is(err, tc.err)) || (tc.err == nil && !tc.unknown && err != nil) {
				t.Fatalf("sends %d, error %v", sends, err)
			}
			if tc.err != nil && !errors.Is(err, tc.err) {
				t.Fatalf("original cause was lost: %v", err)
			}
		})
	}
}

func TestRetryingControllerRejectsSteer(t *testing.T) {
	controller := &SharedController{}
	action := json.RawMessage(`{"op":"steer"}`)
	if _, err := controller.Execute(context.Background(), "00000000-0000-4000-8000-000000000001", nil, action); err == nil {
		t.Fatal("retrying controller accepted a steer")
	}
	initial := &recoveryConnection{execute: func(context.Context, ActionEnvelope) (CommandReceipt, error) {
		t.Fatal("retry helper sent a steer")
		return CommandReceipt{}, nil
	}}
	redial := func(context.Context) (CommandConnection, Hello, error) {
		t.Fatal("retry helper redialed a steer")
		return nil, Hello{}, nil
	}
	if _, err := ExecuteWithRecovery(context.Background(), initial, redial, ActionEnvelope{Action: action}); err == nil {
		t.Fatal("retry helper accepted a steer")
	}
}

func TestCommandRecoveryKeepsIdentityAndFencesUncertainty(t *testing.T) {
	id := "00000000-0000-4000-8000-000000000001"
	instance := "00000000-0000-4000-8000-000000000002"
	env := ActionEnvelope{Namespace: "test", RuntimeInstance: instance, Epoch: 7, RetryWindowID: "00000000-0000-4000-8000-000000000003", CommandID: id, Session: &SessionRef{SessionID: "00000000-0000-4000-8000-000000000004", Generation: 1}, Action: json.RawMessage(`{"op":"stopSession"}`)}
	receipt := CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}
	for _, tc := range []struct {
		name        string
		found       bool
		redialErr   error
		queryErr    error
		foreign     bool
		retryErr    error
		hostError   bool
		wantRetry   int
		wantUnknown bool
	}{
		{name: "receipt recovered", found: true},
		{name: "retry absent receipt", wantRetry: 1},
		{name: "lookup failure", queryErr: io.EOF, wantUnknown: true},
		{name: "reconnect failure", redialErr: io.EOF, wantUnknown: true},
		{name: "different runtime", foreign: true, wantUnknown: true},
		{name: "retry rejected after lost response", retryErr: &HostError{Code: "expiredWindow"}, wantRetry: 1, wantUnknown: true},
		{name: "host decision is not retried", hostError: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			retries := 0
			redials := 0
			initial := &recoveryConnection{execute: func(_ context.Context, e ActionEnvelope) (CommandReceipt, error) {
				if tc.hostError {
					return CommandReceipt{}, &HostError{Code: "unauthorized"}
				}
				e.Action[0] = 'x'
				e.Session.Generation = 99
				return CommandReceipt{}, io.ErrUnexpectedEOF
			}}
			redial := func(context.Context) (CommandConnection, Hello, error) {
				redials++
				if tc.redialErr != nil {
					return nil, Hello{}, tc.redialErr
				}
				actual := instance
				if tc.foreign {
					actual = "00000000-0000-4000-8000-000000000099"
				}
				client := &recoveryConnection{command: func(_ context.Context, key string) (*CommandReceipt, error) {
					if key != id {
						t.Fatal("lookup changed identity")
					}
					if tc.queryErr != nil {
						return nil, tc.queryErr
					}
					if tc.found {
						return &receipt, nil
					}
					return nil, nil
				}, execute: func(_ context.Context, e ActionEnvelope) (CommandReceipt, error) {
					retries++
					if e.CommandID != id || e.Epoch != 7 || string(e.Action) != `{"op":"stopSession"}` || e.Session.Generation != 1 {
						t.Fatalf("retry changed envelope: %+v", e)
					}
					return receipt, tc.retryErr
				}}
				return client, Hello{Namespace: "test", RuntimeInstance: actual}, nil
			}
			got, err := ExecuteWithRecovery(context.Background(), initial, redial, env)
			var unknown *CommandOutcomeUnknown
			if errors.As(err, &unknown) != tc.wantUnknown || retries != tc.wantRetry {
				t.Fatalf("receipt %+v err %v retries %d", got, err, retries)
			}
			if tc.hostError {
				var host *HostError
				if !errors.As(err, &host) || redials != 0 {
					t.Fatalf("host error redialed: %v", err)
				}
			} else if !tc.wantUnknown && err != nil {
				t.Fatal(err)
			}
		})
	}
}
