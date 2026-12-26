//go:build darwin || linux

package startup

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func deliverBossAssistantAnswers(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker) error {
	raw, revision, err := boss.ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return err
	}
	var roster struct {
		SessionID string
		Employees []struct {
			SessionID, SupervisorID, State, WorkGoal string
			Cancelled                                bool
			Blocker                                  *json.RawMessage
			Expiry                                   struct{ Cause string }
			Ticket                                   struct{ AssistantPrompt string }
		}
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return err
	}
	for _, employee := range roster.Employees {
		if employee.WorkGoal == "assistant" && employee.State == "finishing" && (employee.Expiry.Cause == "finished" || employee.Expiry.Cause == "failed") {
			if err := retireBossAssistant(ctx, db, runtime, gate, broker, employee.SessionID, employee.Expiry.Cause); err != nil {
				return err
			}
			continue
		}
		if employee.WorkGoal != "assistant" || employee.State != "working" || employee.Cancelled ||
			employee.Blocker != nil || employee.SupervisorID != roster.SessionID || employee.Ticket.AssistantPrompt == "" {
			continue
		}
		var status, answer string
		err := db.QueryRowContext(ctx, boss.AssistantTerminalResult, employee.SessionID).Scan(&status, &answer)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			return err
		}
		if status == "failed" || strings.TrimSpace(answer) == "" {
			cause := "finished"
			if status == "failed" {
				cause = "failed"
			}
			if err := retireBossAssistant(ctx, db, runtime, gate, broker, employee.SessionID, cause); err != nil {
				return err
			}
			continue
		}
		err = func() error {
			lease, err := gate.TryObserve()
			if err != nil {
				return err
			}
			defer lease.Close()
			return runtime.PostBossAssistantAnswer(ctx, roster.SessionID, employee.SessionID, employee.Ticket.AssistantPrompt, answer, func(ctx context.Context, conn *sql.Conn) error {
				if err := lease.EnsureCoordinatorInTransaction(ctx, conn, roster.SessionID); err != nil {
					return err
				}
				_, current, err := boss.ReadSnapshotInTransaction(ctx, conn)
				if err != nil {
					return err
				}
				if current != revision {
					return errors.New("Boss roster changed before Assistant answer delivery")
				}
				var currentStatus, currentAnswer string
				if err := conn.QueryRowContext(ctx, boss.AssistantTerminalResult, employee.SessionID).Scan(&currentStatus, &currentAnswer); err != nil {
					return err
				}
				if currentStatus != "completed" || currentAnswer != answer {
					return errors.New("Boss Assistant answer changed before delivery")
				}
				return nil
			})
		}()
		if err != nil {
			return err
		}
		if err = retireBossAssistant(ctx, db, runtime, gate, broker, employee.SessionID, "finished"); err != nil {
			return err
		}
	}
	return nil
}

func retireBossAssistant(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, task, cause string) error {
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
	change := func(settle bool) (json.RawMessage, error) {
		conn, err := db.Conn(ctx)
		if err != nil {
			return nil, err
		}
		row, err := lease.RetireCompletedAssistant(ctx, conn, task, cause, settle)
		return row, errors.Join(err, conn.Close())
	}
	raw, err := change(false)
	if err != nil {
		return err
	}
	var employee struct {
		State  string
		Ticket struct{ Reservation, PendingReservation string }
	}
	if err = json.Unmarshal(raw, &employee); err != nil || employee.State == "expired" {
		return err
	}
	if err = runtime.StopBossProviderRuntime(ctx, task); err != nil {
		return err
	}
	for _, reservation := range []string{employee.Ticket.Reservation, employee.Ticket.PendingReservation} {
		if reservation != "" {
			if err = broker.CancelPrepared(task, reservation); err != nil {
				return err
			}
		}
	}
	_, err = change(true)
	return err
}
