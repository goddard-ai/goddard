//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type composerReceipt struct {
	Report       string `json:"report,omitempty"`
	Rejected     bool   `json:"rejected,omitempty"`
	Control      bool   `json:"control,omitempty"`
	SteerTurn    string `json:"steerTurn,omitempty"`
	Transport    string `json:"transport,omitempty"`
	SubmissionID string `json:"submissionId"`
	Prompt       string `json:"prompt"`
	Delivery     string `json:"delivery"`
	Accepted     bool   `json:"accepted"`
	Sender       string `json:"sender,omitempty"`
}

// QueueComposerPrompt commits human intent and its deduplication receipt
// together. The caller owns the task lifecycle through the commit.
func (l *PromptAuthorityLease) QueueComposerPrompt(ctx context.Context, conn *sql.Conn, task, submission, prompt, delivery string) (bool, []string, error) {
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return false, nil, err
	}
	submission, err = wireuuid.Normalize(submission)
	if err != nil {
		return false, nil, err
	}
	if strings.TrimSpace(prompt) == "" || delivery != "queue" && delivery != "interrupt" && delivery != "steer" {
		return false, nil, errors.New("invalid composer submission")
	}
	var snapshot json.RawMessage
	validate := func(_ context.Context, _ *sql.Conn, raw, _ json.RawMessage) error { snapshot = raw; return nil }
	added := false
	var stale []string
	_, err = l.changeEmployee(ctx, conn, id, true, validate, func(state map[string]json.RawMessage, employee map[string]json.RawMessage) (bool, error) {
		if !continuityPresent(employee["ticket"]) {
			return false, errors.New("employee has no admission ticket")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return false, err
		}
		receipts, err := continuityArray(ticket, "composerReceipts")
		if err != nil {
			return false, err
		}
		prior, _, err := findComposerReceipt(receipts, submission)
		if err != nil {
			return false, err
		}
		if prior != nil {
			if prior.Control || prior.Sender != "" || prior.Prompt != prompt || prior.Delivery != delivery {
				return false, errors.New("composer submission id was reused with different content")
			}
			if !prior.Accepted {
				return false, errors.New("composer submission delivery is uncertain; it will not be replayed")
			}
			return false, nil
		}
		controls, err := composerControls(snapshot)
		if err != nil {
			return false, err
		}
		control, ok := controls[id]
		if !ok {
			return false, errors.New("Boss employee is unavailable")
		}
		if control.Reason != nil {
			return false, errors.New(*control.Reason)
		}
		if control.Resumes {
			session, err := storage.ReadComposerResume(ctx, conn, id)
			if err != nil {
				return false, err
			}
			stale, err = requeueEmployeeTicket(state, employee, ticket, id, prompt, session, uint64(time.Now().Unix()), true)
			if err != nil {
				return false, err
			}
		} else {
			if string(employee["state"]) != `"queued"` {
				return false, ErrComposerLive
			}
			if err = appendEmployeePrompt(employee, ticket, prompt); err != nil {
				return false, err
			}
		}
		receipt, _ := json.Marshal(composerReceipt{SubmissionID: submission, Prompt: prompt, Delivery: delivery, Accepted: true})

		ticket["humanInteraction"] = json.RawMessage("true")
		ticket["composerReceipts"], _ = json.Marshal(append(receipts, receipt))
		employee["ticket"], err = json.Marshal(ticket)
		added = err == nil
		return added, err
	})
	if err != nil {
		return false, nil, err
	}
	return added, stale, nil
}
