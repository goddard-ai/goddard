//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrComposerLive asks the lifecycle owner to deliver through the existing
// runtime. QueueComposerPrompt has already checked for a prior receipt.
var ErrComposerLive = errors.New("employee prompt requires live delivery")

type liveComposerTicket struct {
	state, employee, ticket composerFields
	employees, receipts     []json.RawMessage
	index                   int
	revision                int64
}

func readLiveComposer(ctx context.Context, conn *sql.Conn, task string) (*liveComposerTicket, error) {
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return nil, err
	}
	controls, err := composerControls(raw)
	if err != nil {
		return nil, err
	}
	control, ok := controls[task]
	if !ok || control.Resumes || control.Reason != nil {
		return nil, nil
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	for i, entry := range employees {
		employee, err := continuityObject(entry)
		if err != nil {
			return nil, err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, err
		}
		if id != task {
			continue
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return nil, err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return nil, err
		}
		if lifecycle != "working" || employeeRestartPending(employee) || cancelled || !continuityPresent(employee["ticket"]) {
			return nil, nil
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return nil, err
		}
		receipts, err := continuityArray(ticket, "composerReceipts")
		if err != nil {
			return nil, err
		}
		return &liveComposerTicket{state: state, employee: employee, ticket: ticket, employees: employees, receipts: receipts, index: i, revision: revision}, nil
	}
	return nil, nil
}

func findComposerReceipt(receipts []json.RawMessage, id string) (*composerReceipt, error) {
	for _, raw := range receipts {
		var prior composerReceipt
		if err := json.Unmarshal(raw, &prior); err != nil {
			return nil, err
		}
		key, err := wireuuid.Normalize(prior.SubmissionID)
		if err != nil {
			return nil, err
		}
		if key == id {
			return &prior, nil
		}
	}
	return nil, nil
}

// AcceptLiveComposer runs inside the live session queue write. Neither the
// queue entry nor the deduplication receipt can commit without the other.
func (l *PromptAuthorityLease) AcceptLiveComposer(ctx context.Context, conn *sql.Conn, task, id, prompt, delivery string) error {
	return l.AcceptEmployeePrompt(ctx, conn, task, ControlPrompt{ID: id, Prompt: prompt, Delivery: delivery})
}

func (l *PromptAuthorityLease) AcceptEmployeePrompt(ctx context.Context, conn *sql.Conn, task string, input ControlPrompt) error {
	delivery := input.Delivery
	row, err := readLiveComposer(ctx, conn, task)
	if err != nil {
		return err
	}
	if row == nil {
		return errors.New("employee is no longer working")
	}
	if delivery != "queue" && delivery != "interrupt" {
		return errors.New("employee has no steerable running turn")
	}
	if input.Sender != "" {
		if err = l.requireControl(ctx, conn, row.state, row.employee, input.Sender); err != nil {
			return err
		}
	}
	return l.saveEmployeeReceipt(ctx, conn, row, input)
}

func (l *PromptAuthorityLease) saveEmployeeReceipt(ctx context.Context, conn *sql.Conn, row *liveComposerTicket, input ControlPrompt) error {
	id, prompt, delivery := input.ID, input.Prompt, input.Delivery
	prior, err := findComposerReceipt(row.receipts, id)
	if err != nil {
		return err
	}
	if prior != nil {
		return errors.New("employee submission already recorded")
	}
	receipt, _ := json.Marshal(composerReceipt{SubmissionID: id, Prompt: prompt, Delivery: delivery, Accepted: true, Sender: input.Sender})
	row.ticket["composerReceipts"], _ = json.Marshal(append(row.receipts, receipt))
	row.employee["ticket"], _ = json.Marshal(row.ticket)
	row.employees[row.index], _ = json.Marshal(row.employee)
	row.state["employees"], _ = json.Marshal(row.employees)
	if _, err = incrementEnqueueCounter(row.state, "revision"); err != nil {
		return err
	}
	updated, err := json.Marshal(row.state)
	if err != nil {
		return err
	}
	_, err = l.SaveSnapshotInTransaction(ctx, conn, &row.revision, updated)
	return err
}

// AuthorizeLiveComposer is read-only. The runtime submits the queue head
// only if its durable sender and receipt still matches the active employee.
func AuthorizeLiveComposer(ctx context.Context, conn *sql.Conn, task, id, prompt string, sender *string) (bool, error) {
	row, err := readLiveComposer(ctx, conn, task)
	if err != nil || row == nil {
		return false, err
	}
	receipt, err := findComposerReceipt(row.receipts, id)
	if err != nil || receipt == nil {
		return false, err
	}
	if sender == nil && receipt.Sender != "" || sender != nil && (receipt.Sender == "" || receipt.Sender != *sender) {
		return false, nil
	}
	return receipt.Accepted && receipt.Prompt == prompt && (receipt.Delivery == "queue" || receipt.Delivery == "interrupt"), nil
}
