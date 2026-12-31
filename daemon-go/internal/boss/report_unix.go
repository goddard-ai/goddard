//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// AuthorizeReport pins rotation state through the submission transaction.
// Reports survive the sender's retirement. Only the recipient must be live.
func (g *PromptAuthorityGate) AuthorizeReport(ctx context.Context, task string, prompt storage.SubmittedPrompt) (*storage.ReportAuthorization, func(), error) {
	lease, err := g.TryObserve()
	if errors.Is(err, ErrPromptAuthorityBusy) {
		return nil, nil, storage.ErrAgentQueueRetry
	}
	if err != nil {
		return nil, nil, err
	}
	check := func(ctx context.Context, conn *sql.Conn, opening bool) error {
		role, _, err := ReadPromptRolesInTransaction(ctx, conn, task, task)
		if err != nil {
			return err
		}
		if role.BossPrincipal() {
			return lease.EnsureCoordinatorInTransaction(ctx, conn, task)
		}
		if !role.Employee {
			return ErrCoordinatorUnavailable
		}
		raw, _, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		employee, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		active, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if expired || cancelled || !continuityPresent(employee["ticket"]) {
			return ErrCoordinatorUnavailable
		}
		if active == "dispatching" || active == "queued" {
			return storage.ErrAgentQueueRetry
		}
		if active != "working" {
			return ErrCoordinatorUnavailable
		}
		if !opening {
			return nil
		}
		// A durable steer attempt must not also open a new turn.
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		receipts, err := continuityArray(ticket, "composerReceipts")
		if err != nil {
			return err
		}
		prior, _, err := findComposerReceipt(receipts, prompt.MessageID)
		if err != nil {
			return err
		}
		if prior != nil && !prior.Rejected {
			return storage.ErrReportSteerPending
		}
		return nil
	}
	permission := &storage.ReportAuthorization{}
	permission.Check = func(ctx context.Context, conn *sql.Conn) error {
		return check(ctx, conn, true)
	}
	permission.Steer = func(ctx context.Context, conn *sql.Conn, delivery storage.EmployeeSteerDelivery) error {
		return queueAttemptTransaction(ctx, conn, func() error {
			if err := check(ctx, conn, false); err != nil {
				return err
			}
			return lease.recordReportSteer(ctx, conn, task, prompt, delivery)
		})
	}
	return permission, lease.Close, nil
}

// ReportBlocker writes the employee flag in the same transaction as the
// recipient's queue entry. A chain carries the blocker in its own disposition.
func (g *PromptAuthorityGate) ReportBlocker(ctx context.Context, db *sql.DB, caller, message string, live *storage.LiveSessions, deliver func(context.Context, storage.BossReport, func(context.Context, *sql.Conn) error) error) error {
	message = strings.TrimSpace(message)
	if message == "" {
		return errors.New("a blocker report needs a message")
	}
	if utf8.RuneCountInString(message) > 1000 {
		return errors.New("a blocker report exceeds 1000 characters")
	}
	lease, err := g.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	next, employee, err := flagBlocker(raw, caller, message)
	if err != nil {
		return err
	}
	if err := verifyEmployeeGrant(ctx, employee); err != nil {
		return err
	}
	chain, err := FindChainBinding(raw, caller)
	if err != nil {
		return err
	}
	var target string
	if chain == nil {
		target, err = blockerTarget(ctx, db, raw, employee)
		if err != nil {
			return err
		}
	}
	commit := func(ctx context.Context, conn *sql.Conn) error {
		var active bool
		if err := conn.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND boss_managed=1 AND archived_at IS NULL)", caller).Scan(&active); err != nil {
			return err
		}
		if !active {
			return errors.New("only a Boss employee can report a blocker")
		}
		if target != "" {
			role, _, err := ReadPromptRolesInTransaction(ctx, conn, target, target)
			if err != nil {
				return err
			}
			if role.BossPrincipal() {
				if err = lease.EnsureCoordinatorInTransaction(ctx, conn, target); err != nil {
					return err
				}
			} else if !role.Employee {
				return ErrCoordinatorUnavailable
			}
		}
		_, err := lease.SaveSnapshotInTransaction(ctx, conn, &revision, next)
		return err
	}
	if target == "" {
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		return queueAttemptTransaction(ctx, conn, func() error { return commit(ctx, conn) })
	}
	if live == nil || deliver == nil {
		return errors.New("Boss report delivery is unavailable")
	}
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	payload, name, err := blockerTrigger(live, employee, caller, id)
	if err != nil {
		return err
	}
	prompt := fmt.Sprintf("Employee %s (%s) reports a blocker that needs your attention: %s", name, caller, message)
	return deliver(ctx, storage.BossReport{Target: target, Sender: caller, ID: id, Content: prompt, Trigger: payload}, commit)
}

func blockerTrigger(live *storage.LiveSessions, employee planFields, caller, id string) (json.RawMessage, string, error) {
	identity, err := continuityObject(employee["identity"])
	if err != nil {
		return nil, "", err
	}
	name, err := continuityRequired[string](identity, "name")
	if err != nil {
		return nil, "", err
	}
	title, err := planStringDefault(employee, "jobTitle", name)
	if err != nil {
		return nil, "", err
	}
	trigger := map[string]any{"eventId": id, "employee": caller, "employeeName": name, "jobTitle": title, "kind": "blocker", "boundary": "opening"}
	if ref := live.ReportReference(caller); ref != nil {
		trigger["referenceContext"] = ref
	}
	payload, err := json.Marshal(trigger)
	if err != nil {
		return nil, "", err
	}
	return payload, name, nil
}

func flagBlocker(raw json.RawMessage, caller, message string) (json.RawMessage, planFields, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, nil, err
	}
	entries, err := continuityArray(state, "employees")
	if err != nil {
		return nil, nil, err
	}
	for i, entry := range entries {
		employee, err := continuityObject(entry)
		if err != nil {
			return nil, nil, err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, nil, err
		}
		if id != caller {
			continue
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return nil, nil, err
		}
		moving, err := bossBoolDefault(employee, "workspaceTransition")
		if err != nil {
			return nil, nil, err
		}
		if moving {
			return nil, nil, errors.New("employee is switching workspace; try again after the move")
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return nil, nil, err
		}
		if expired || cancelled || string(employee["state"]) == `"finishing"` {
			return nil, nil, errors.New("employee is no longer active")
		}
		employee["blocker"], _ = json.Marshal(message)
		entries[i], err = json.Marshal(employee)
		if err != nil {
			return nil, nil, err
		}
		state["employees"], err = json.Marshal(entries)
		if err != nil {
			return nil, nil, err
		}
		if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
			return nil, nil, err
		}
		next, err := json.Marshal(state)
		return next, employee, err
	}
	return nil, nil, errors.New("only a Boss employee can report a blocker")
}

func blockerTarget(ctx context.Context, db *sql.DB, raw json.RawMessage, employee planFields) (string, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return "", err
	}
	supervisor, err := optionalPlanUUID(employee, "supervisorId")
	if err != nil {
		return "", err
	}
	if supervisor != "" {
		role, _, err := decodePromptRoles(raw, [2]string{supervisor, supervisor})
		if err != nil {
			return "", err
		}
		if role.Planning {
			var active bool
			if err = db.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND archived_at IS NULL)", supervisor).Scan(&active); err != nil {
				return "", err
			}
			if active {
				return supervisor, nil
			}
		}
		if role.Employee {
			parent, err := lookupAssignmentEmployee(state, supervisor, false)
			if err != nil {
				return "", err
			}
			expired, err := bossEmployeeExpired(parent)
			if err != nil {
				return "", err
			}
			if !expired && string(parent["state"]) != `"finishing"` {
				return supervisor, nil
			}
		}
	}
	return optionalPlanUUID(state, "sessionId")
}

type employeeAssignmentKey struct{}

func verifyEmployeeGrant(ctx context.Context, employee map[string]json.RawMessage) error {
	if expected, ok := ctx.Value(employeeAssignmentKey{}).(employeeAssignment); ok {
		current, err := activeEmployeeAssignment(employee)
		if err != nil || current == nil || *current != expected {
			return errors.New("employee assignment grant expired")
		}
	}
	return nil
}

// EmployeeAgentAuthority binds scoped commands to the launch ticket.
// Recheck it under the roster lease before accessing assignment data.
func EmployeeAgentAuthority(ctx context.Context, db *sql.DB, task string) (func(context.Context) context.Context, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	role, _, err := decodePromptRoles(raw, [2]string{task, task})
	if err != nil || !role.Employee || role.RetiredEmployee || role.BossPrincipal() || role.Counsel {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || employee == nil {
		return nil, err
	}
	expected, err := activeEmployeeAssignment(employee)
	if err != nil || expected == nil {
		return nil, err
	}
	return func(ctx context.Context) context.Context {
		return context.WithValue(ctx, employeeAssignmentKey{}, *expected)
	}, nil
}

// The triggering queue entry, rather than a live sender grant, authorizes
// a report. The sender can retire between enqueue and delivery.
func (l *PromptAuthorityLease) recordReportSteer(ctx context.Context, conn *sql.Conn, task string, prompt storage.SubmittedPrompt, delivery storage.EmployeeSteerDelivery) error {
	var trigger struct{ Kind, Employee, EventID, Boundary string }
	if !prompt.Hidden || prompt.SentByTask == nil || delivery.Transport == "" || delivery.Turn == "" || delivery.Accepted && delivery.Rejected ||
		json.Unmarshal(prompt.ReportTrigger, &trigger) != nil || trigger.Employee != *prompt.SentByTask ||
		trigger.EventID != prompt.MessageID || trigger.Boundary != "opening" {
		return errors.New("invalid employee report steer")
	}
	row, err := readLiveComposer(ctx, conn, task)
	if err != nil {
		return err
	}
	if row == nil {
		return storage.ErrAgentQueueRetry
	}
	prior, index, err := findComposerReceipt(row.receipts, prompt.MessageID)
	if err != nil {
		return err
	}
	intent := composerReceipt{SubmissionID: prompt.MessageID, Sender: *prompt.SentByTask, Control: true, Prompt: prompt.Message, Delivery: "steer", SteerTurn: delivery.Turn, Transport: delivery.Transport, Report: string(prompt.ReportTrigger)}
	if delivery.Accepted || delivery.Rejected {
		if prior == nil || *prior != intent {
			return errors.New("employee report steer changed")
		}
		intent.Accepted, intent.Rejected = delivery.Accepted, delivery.Rejected
		row.receipts[index], _ = json.Marshal(intent)
	} else {
		if prior != nil {
			return storage.ErrReportSteerPending
		}
		ready, err := storage.ReportSenderSettled(ctx, conn, *prompt.SentByTask, trigger.Kind)
		if err != nil {
			return err
		}
		if !ready {
			return storage.ErrAgentQueueRetry
		}
		raw, _ := json.Marshal(intent)
		row.receipts = append(row.receipts, raw)
	}
	return l.writeComposerReceipts(ctx, conn, row)
}
