//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func validateEmployeeRevival(state planFields, task, caller string) error {
	raw, err := json.Marshal(state)
	if err != nil {
		return err
	}
	controls, err := composerControls(raw)
	if err != nil {
		return err
	}
	control := controls[task]
	if control.Reason != nil {
		return errors.New(*control.Reason)
	}
	if !control.Resumes {
		return errors.New("employee is no longer expired")
	}
	binding, err := FindChainBinding(raw, task)
	if err != nil {
		return err
	}
	if binding != nil && caller != "" {
		return errors.New("chain attempts requeue through chain controls; direct resume requires a human")
	}
	return nil
}

func recordEmployeeResume(ticket, employee planFields) (string, error) {
	var count uint32
	if continuityPresent(ticket["resumeCount"]) {
		if err := json.Unmarshal(ticket["resumeCount"], &count); err != nil {
			return "", err
		}
	}
	var expiry struct {
		Cause           string
		PendingQuestion *string
	}
	expiry.Cause = "finished"
	if continuityPresent(employee["expiry"]) {
		if err := json.Unmarshal(employee["expiry"], &expiry); err != nil {
			return "", err
		}
	}
	phrase := map[string]string{
		"finished": "finished", "failed": "a failed turn",
		"exitedMidTurn": "the provider process exited mid-turn",
		"exitedIdle":    "the provider process exited while idle",
		"parkedWork":    "prompts stayed parked in its queue",
		"unansweredAsk": "a question went unanswered",
		"stopped":       "a supervisor stopped it", "restarted": "a daemon restart",
	}[expiry.Cause]
	if phrase == "" {
		return "", errors.New("unknown employee expiry cause")
	}
	if count < math.MaxUint32 {
		count++
	}
	ticket["resumeCount"], _ = json.Marshal(count)
	ticket["lastResumedCause"], _ = json.Marshal(expiry.Cause)
	prompt := fmt.Sprintf("You were interrupted — %s. Verify the state of your partial work before continuing where it left off.", phrase)
	if expiry.PendingQuestion != nil {
		prompt += fmt.Sprintf(` Your unanswered question was: "%s"`, *expiry.PendingQuestion)
	}
	return prompt, nil
}

func (g *PromptAuthorityGate) ResumeEmployee(ctx context.Context, db *sql.DB, caller, task string, retryPlan bool) ([]string, error) {
	var stale []string
	err := g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if retryPlan {
			attempt, err := blockedPlanAttempt(employee)
			if err != nil {
				return err
			}
			if !expired {
				return beginPlanRetry(ctx, conn, state, employee, task, attempt)
			}
		}
		if !expired {
			return fmt.Errorf("employee %s is still live — prompt it instead of resuming", task)
		}
		if employeeRestartPending(employee) || continuityPresent(employee["resourceRelease"]) {
			return errors.New("employee is still retiring its runtime")
		}
		if err = validateEmployeeRevival(state, task, caller); err != nil {
			return err
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		prompt, err := recordEmployeeResume(ticket, employee)
		if err != nil {
			return err
		}
		stale, err = queueEmployeeGeneration(state, employee, ticket, task, "", prompt, session, uint64(time.Now().Unix()), true)
		if err != nil {
			return err
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
	if err != nil {
		return nil, err
	}
	return stale, nil
}

// The same retirement journal handles a permission change and the subsequent
// retry. Fence the retry to the exact attempt that was blocked.
func blockedPlanAttempt(employee planFields) (string, error) {
	var ready deliveryReadiness
	if json.Unmarshal(employee["planReadiness"], &ready) != nil || ready.Phase != "blocked" || ready.Attempt == "" {
		return "", errors.New("required-plan attempt is not blocked")
	}
	return ready.Attempt, nil
}

func beginPlanRetry(ctx context.Context, conn *sql.Conn, state, employee planFields, task, attempt string) error {
	if employeeRestartPending(employee) || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
		return errors.New("employee is not available for plan retry")
	}
	var ready deliveryReadiness
	var current PlanBinding
	if json.Unmarshal(employee["planReadiness"], &ready) != nil || json.Unmarshal(employee["planBinding"], &current) != nil || current.RevisionID == "" || ready.Binding != current || string(employee["assignmentKind"]) == `"research"` {
		return errors.New("required-plan binding changed before retry")
	}
	snapshot, err := json.Marshal(state)
	if err != nil {
		return err
	}
	binding, err := FindChainBinding(snapshot, task)
	if err != nil {
		return err
	}
	if binding != nil {
		return errors.New("chain employees require chain controls")
	}
	record, err := json.Marshal(employee)
	if err != nil {
		return err
	}
	if err = ValidateEmployeePlanBinding(snapshot, record, true); err != nil {
		return err
	}
	if _, err = storage.ReadComposerResume(ctx, conn, task); err != nil {
		return err
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return err
	}
	generation, err := continuityRequired[uint64](ticket, "generation")
	if err != nil {
		return err
	}
	employee["permissionTransition"], err = json.Marshal(permissionTransition{Generation: generation, Resume: true, PlanRetryAttempt: attempt})
	return err
}
