//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type composerFields = map[string]json.RawMessage

// Preserve prior attempts, including sealed handoffs. Only unbound later
// admissions may be fenced when a human resumes the latest employee.
func resumeChain(chain composerFields, id string, now uint64) (bool, error) {
	steps, err := continuityArray(chain, "steps")
	if err != nil {
		return false, err
	}
	var index, position int
	found := false
	for i, raw := range steps {
		step, err := continuityObject(raw)
		if err != nil {
			return false, err
		}
		attempts, err := continuityArray(step, "attempts")
		if err != nil {
			return false, err
		}
		for j, entry := range attempts {
			attempt, err := continuityObject(entry)
			if err != nil {
				return false, err
			}
			employee, err := optionalPlanUUID(attempt, "employeeId")
			if err != nil {
				return false, err
			}
			if employee == id {
				index, position, found = i, j, true
			}
		}
	}
	if !found {
		return false, nil
	}
	version, err := continuityRequired[uint64](chain, "definitionVersion")
	if err != nil {
		return false, err
	}
	revision, err := continuityRequired[uint64](chain, "revision")
	if err != nil {
		return false, err
	}
	if revision == math.MaxUint64 {
		return false, errors.New("chain revision exhausted")
	}
	revision++
	ids := [3]string{}
	for i := range ids {
		ids[i], err = resourcebroker.NewReservationID()
		if err != nil {
			return false, err
		}
	}
	for i := index; i < len(steps); i++ {
		step, err := continuityObject(steps[i])
		if err != nil {
			return false, err
		}
		attempts, err := continuityArray(step, "attempts")
		if err != nil {
			return false, err
		}
		start := 0
		if i == index {
			previous, err := continuityObject(attempts[position])
			if err != nil {
				return false, err
			}
			if string(previous["executionReleased"]) != "true" || string(previous["workspaceReleased"]) != "true" {
				return false, errors.New("employee must release execution and workspace before resuming")
			}
			start = position + 1
		}
		for j := start; j < len(attempts); j++ {
			pending, err := continuityObject(attempts[j])
			if err != nil {
				return false, err
			}
			if continuityPresent(pending["employeeId"]) {
				return false, errors.New("a successor already owns this chain")
			}
			pending["status"] = json.RawMessage(`"cancelled"`)
			pending["executionReleased"] = json.RawMessage("true")
			pending["workspaceReleased"] = json.RawMessage("true")
			attempts[j], _ = json.Marshal(pending)
		}
		if i == index {
			next, err := json.Marshal(map[string]any{
				"id": ids[0], "dispatchId": ids[1], "definitionVersion": version, "employeeId": id, "status": "queued", "createdAt": now,
				"executionReleased": false, "workspaceReleased": false, "handoffAccepted": false,
				"startingRevision": nil, "workspace": nil, "provisionalResult": nil, "terminal": nil, "sealed": nil, "reconciledRetryRevision": nil,
			})
			if err != nil {
				return false, err
			}
			attempts = append(attempts, next)
			step["status"] = json.RawMessage(`"queued"`)
		} else {
			step["status"] = json.RawMessage(`"notStarted"`)
		}
		step["attempts"], _ = json.Marshal(attempts)
		steps[i], _ = json.Marshal(step)
	}
	if continuityPresent(chain["attention"]) {
		attention, err := continuityObject(chain["attention"])
		if err != nil {
			return false, err
		}
		attention["handledAt"], _ = json.Marshal(now)
		chain["attention"], _ = json.Marshal(attention)
	}
	history, err := continuityArray(chain, "history")
	if err != nil {
		return false, err
	}
	event, err := json.Marshal(map[string]any{"eventId": ids[2], "actor": map[string]string{"type": "human"}, "step": index, "attemptId": ids[0], "definitionVersion": version, "revision": revision, "event": "employee re-admitted by direct prompt", "at": now})
	if err != nil {
		return false, err
	}
	chain["history"], _ = json.Marshal(append(history, event))
	chain["revision"], _ = json.Marshal(revision)
	chain["currentStep"], _ = json.Marshal(index)
	chain["status"] = json.RawMessage(`"queued"`)
	chain["reason"] = json.RawMessage(`"employee resumed by direct prompt"`)
	chain["steps"], _ = json.Marshal(steps)
	return true, nil
}

func reopenComposerLinks(state, employee composerFields, id string, generation, now uint64) error {
	chains, err := continuityArray(state, "chains")
	if err != nil {
		return err
	}
	for i, raw := range chains {
		chain, err := continuityObject(raw)
		if err != nil {
			return err
		}
		changed, err := resumeChain(chain, id, now)
		if err != nil {
			return err
		}
		if changed {
			chains[i], _ = json.Marshal(chain)
			state["chains"], _ = json.Marshal(chains)
		}
	}
	waves, err := continuityArray(state, "waves")
	if err != nil {
		return err
	}
	for i, raw := range waves {
		wave, err := continuityObject(raw)
		if err != nil {
			return err
		}
		members, err := continuityArray(wave, "members")
		if err != nil {
			return err
		}
		for j, entry := range members {
			member, err := continuityObject(entry)
			if err != nil {
				return err
			}
			session, err := continuityUUID(member, "sessionId")
			if err != nil {
				return err
			}
			if session != id {
				continue
			}
			delete(member, "outcome")
			delete(wave, "resolvedAt")
			members[j], _ = json.Marshal(member)
			wave["members"], _ = json.Marshal(members)
			waves[i], _ = json.Marshal(wave)
			state["waves"], _ = json.Marshal(waves)
			break
		}
	}
	return nil
}

func advanceOutcomeAssignment(state, employee composerFields, id string, generation, now uint64) error {
	if !continuityPresent(employee["assignment"]) {
		return nil
	}
	assignment, err := continuityObject(employee["assignment"])
	if err != nil {
		return err
	}
	outcomeID, err := continuityUUID(assignment, "outcomeId")
	if err != nil {
		return err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return err
	}
	for i, raw := range outcomes {
		outcome, err := continuityObject(raw)
		if err != nil {
			return err
		}
		key, err := continuityUUID(outcome, "id")
		if err != nil {
			return err
		}
		if key != outcomeID {
			continue
		}
		rows, err := continuityArray(outcome, "assignments")
		if err != nil {
			return err
		}
		for j, entry := range rows {
			row, err := continuityObject(entry)
			if err != nil {
				return err
			}
			session, err := continuityUUID(row, "session")
			if err != nil {
				return err
			}
			if session != id {
				continue
			}
			var prior uint64
			if row["generation"] != nil {
				prior, err = continuityRequired[uint64](row, "generation")
			}
			if err != nil {
				return err
			}
			if prior == generation {
				return errors.New("assignment generation already exists")
			}
			if prior == generation-1 && !continuityPresent(row["settled"]) {
				row["settled"], _ = json.Marshal(map[string]any{"verdict": "superseded", "blocked": false, "at": now})
				rows[j], _ = json.Marshal(row)
			}
		}
		finishes, err := bossBoolDefault(assignment, "finishesOutcome")
		if err != nil {
			return err
		}
		row := map[string]any{"session": id, "generation": generation, "identity": employee["identity"], "jobTitle": employee["jobTitle"], "assignedAt": now, "finishesOutcome": finishes}
		if !finishes && continuityPresent(assignment["afterSuccess"]) {
			row["afterSuccess"] = assignment["afterSuccess"]
		}
		if continuityPresent(assignment["prerequisites"]) {
			row["prerequisites"] = assignment["prerequisites"]
		}
		encoded, err := json.Marshal(row)
		if err != nil {
			return err
		}
		outcome["assignments"], _ = json.Marshal(append(rows, encoded))
		outcomes[i], _ = json.Marshal(outcome)
		state["outcomes"], _ = json.Marshal(outcomes)
		break
	}
	return nil
}

func requeueEmployeeTicket(state, employee, ticket composerFields, id, prompt string, session storage.ComposerResume, now uint64, revival bool) ([]string, error) {
	return queueEmployeeGeneration(state, employee, ticket, id, prompt, "", session, now, revival)
}

func queueEmployeeGeneration(state, employee, ticket composerFields, id, prompt, resume string, session storage.ComposerResume, now uint64, revival bool) ([]string, error) {
	generation, err := continuityRequired[uint64](ticket, "generation")
	if err != nil || generation == math.MaxUint64 {
		return nil, errors.New("invalid admission generation")
	}
	generation++
	// A permission restart continues the existing chain attempt and grants.
	// Only a revival reopens settled ownership and clears prior authority.
	if revival {
		if err := reopenComposerLinks(state, employee, id, generation, now); err != nil {
			return nil, err
		}
	}
	if err := advanceOutcomeAssignment(state, employee, id, generation, now); err != nil {
		return nil, err
	}
	var stale []string
	for _, field := range []string{"reservation", "pendingReservation"} {
		reservation, err := optionalPlanUUID(ticket, field)
		if err != nil {
			return nil, err
		}
		if reservation != "" {
			stale = append(stale, reservation)
		}
		delete(ticket, field)
	}
	if continuityPresent(ticket["pendingResources"]) {
		ticket["resources"] = ticket["pendingResources"]
	}
	for _, field := range []string{"assignmentReservation", "pendingResources", "blockedBy", "dispatchEvent"} {
		delete(ticket, field)
	}
	ticket["forceStart"] = json.RawMessage("false")
	ticket["humanInteraction"] = json.RawMessage("false")
	ticket["generation"], _ = json.Marshal(generation)
	ticket["sequence"], err = incrementEnqueueCounter(state, "nextSequence")
	if err != nil {
		return nil, err
	}
	transferred, err := continuityArray(ticket, "transferredPromptIds")
	if err != nil {
		return nil, err
	}
	seen := map[string]bool{}
	for _, entry := range transferred {
		var key string
		if json.Unmarshal(entry, &key) != nil {
			return nil, errors.New("invalid transferred prompt identity")
		}
		seen[key] = true
	}
	pending := []json.RawMessage{}
	if resume != "" {
		notice, _ := json.Marshal(resume)
		pending = append(pending, notice)
	}
	for _, entry := range session.Parked {
		if seen[entry.ID] {
			continue
		}
		key, _ := json.Marshal(entry.ID)
		transferred = append(transferred, key)
		text, _ := json.Marshal(entry.Content)
		pending = append(pending, text)
		seen[entry.ID] = true
	}
	if len(transferred) > 0 {
		ticket["transferredPromptIds"], _ = json.Marshal(transferred)
	}
	text, _ := json.Marshal(prompt)
	if session.Started || resume != "" {
		prior, err := continuityArray(ticket, "pendingPrompts")
		if err != nil {
			return nil, err
		}
		pending = append(pending, prior...)
		if session.Started {
			ticket["prompt"] = json.RawMessage(`""`)
		}
		if prompt != "" {
			pending = append(pending, text)
		}
		ticket["pendingPrompts"], _ = json.Marshal(pending)
	} else {
		ticket["prompt"] = text
		delete(ticket, "pendingPrompts")
	}
	employee["state"] = json.RawMessage(`"queued"`)
	employee["queuedAt"], _ = json.Marshal(now)
	if revival {
		for _, key := range []string{"expiredAt", "blocker", "planReadiness", "expiry"} {
			delete(employee, key)
		}
		for _, key := range []string{"expired", "cancelled", "bossAuthority", "workspaceTransition"} {
			employee[key] = json.RawMessage("false")
		}
	}
	return stale, nil
}
