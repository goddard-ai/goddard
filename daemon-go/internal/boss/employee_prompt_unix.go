//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// QueueControlPrompt updates queued and expired tickets under the sender's
// authority. A live route repeats authorization in the queue transaction.
func (l *PromptAuthorityLease) QueueControlPrompt(ctx context.Context, conn *sql.Conn, task string, input ControlPrompt) ([]string, error) {
	if strings.TrimSpace(input.Prompt) == "" {
		return nil, errors.New("employee prompts cannot be empty")
	}
	if input.Delivery != "queue" && input.Delivery != "interrupt" && input.Delivery != "steer" {
		return nil, errors.New("invalid employee prompt delivery")
	}
	var snapshot json.RawMessage
	validate := func(_ context.Context, _ *sql.Conn, raw, _ json.RawMessage) error { snapshot = raw; return nil }
	var stale []string
	_, err := l.changeEmployee(ctx, conn, task, true, validate, func(state, employee map[string]json.RawMessage) (bool, error) {
		if input.Sender != "" {
			if err := l.requireControl(ctx, conn, state, employee, input.Sender); err != nil {
				return false, err
			}
		}
		controls, err := composerControls(snapshot)
		if err != nil {
			return false, err
		}
		control, ok := controls[task]
		if !ok || employeeRestartPending(employee) {
			return false, errors.New("employee is unavailable")
		}
		if control.Reason != nil {
			return false, errors.New(*control.Reason)
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return false, err
		}
		if control.Resumes {
			if input.Sender != "" {
				binding, err := FindChainBinding(snapshot, task)
				if err != nil {
					return false, err
				}
				if binding != nil {
					return false, errors.New("chain attempts requeue through chain controls; direct resume requires a human")
				}
			}
			if input.JobTitle != nil {
				if err := setEmployeeJobTitle(employee, *input.JobTitle); err != nil {
					return false, err
				}
			}
			session, err := storage.ReadComposerResume(ctx, conn, task)
			if err != nil {
				return false, err
			}
			stale, err = requeueEmployeeTicket(state, employee, ticket, task, input.Prompt, session, uint64(time.Now().Unix()), true)
			if err != nil {
				return false, err
			}
		} else {
			if string(employee["state"]) == `"queued"` && input.Delivery == "steer" {
				return false, errors.New("employee is queued, not running — steer needs a live turn")
			}
			if string(employee["state"]) != `"queued"` {
				return false, ErrComposerLive
			}
			if err = appendEmployeePrompt(employee, ticket, input.Prompt); err != nil {
				return false, err
			}
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err == nil, err
	})
	return stale, err
}

func appendEmployeePrompt(employee, ticket planFields, prompt string) error {
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return err
	}
	if cancelled {
		return errors.New("employee ticket is cancelled")
	}
	pending, err := continuityArray(ticket, "pendingPrompts")
	if err != nil {
		return err
	}
	text, _ := json.Marshal(prompt)
	ticket["pendingPrompts"], err = json.Marshal(append(pending, text))
	return err
}

func setEmployeeJobTitle(employee planFields, title string) error {
	title = strings.TrimSpace(title)
	if title == "" || utf8.RuneCountInString(title) > 100 {
		return errors.New("name must contain 1–100 characters")
	}
	employee["jobTitle"], _ = json.Marshal(title)
	return nil
}
