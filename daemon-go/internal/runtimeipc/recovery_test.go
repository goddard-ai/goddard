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
