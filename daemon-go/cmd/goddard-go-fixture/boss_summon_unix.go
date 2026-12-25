//go:build darwin || linux

package main

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type fixtureBossSummonState struct {
	SessionID, PersonaID, EmployeePersonaID string
	Personas                                []struct {
		ID             string
		DefaultPurpose *string
		Permissions    json.RawMessage
		PinnedFiles    []string
	}
	Employees, RetiredEmployees []struct {
		SessionID, RequestID, RequestFingerprint string
	}
	Outcomes []struct {
		ID, State, SuccessCriteria string
		PlanID                     *string
	}
}

func fixtureBossSummon(db *sql.DB, root string, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, wake func()) *backend.BossSummonBackend {
	var mu sync.Mutex
	return &backend.BossSummonBackend{Enabled: func(context.Context) bool { return true }, Submit: func(ctx context.Context, caller string, input backend.BossSummonRequest) (backend.BossSummonResult, error) {
		var result backend.BossSummonResult
		if caller != "" {
			return result, errors.New("fixture Boss summon requires a human client")
		}
		if input.WorkGoal != "actor" || ((input.OutcomeID == nil) == fixtureSummonNull(input.NewOutcome)) || input.Provider == nil || input.Model == nil || strings.TrimSpace(*input.Model) == "" ||
			(*input.Provider != "codex" && *input.Provider != "devin") || input.GroupID != nil || input.BaseBranch != nil || input.AdoptWorktree != nil ||
			(input.Workspace != nil && *input.Workspace != "local") || input.ServiceTier != nil || input.Plan != nil || input.Item != nil ||
			!fixtureSummonNull(input.Permissions) || !fixtureSummonNull(input.Resources) {
			return result, errors.New("fixture summon requires a local Actor, explicit model, and an unplanned outcome")
		}
		mu.Lock()
		defer mu.Unlock()
		raw, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return result, err
		}
		var state fixtureBossSummonState
		if len(raw) == 0 || json.Unmarshal(raw, &state) != nil || state.SessionID == "" {
			return result, errors.New("open the boss before summoning employees")
		}
		fingerprint, legacyFingerprint, err := backend.BossSummonFingerprints(input)
		if err != nil {
			return result, err
		}
		if input.RequestID != nil {
			for _, roster := range [][]struct{ SessionID, RequestID, RequestFingerprint string }{state.Employees, state.RetiredEmployees} {
				for _, old := range roster {
					if old.RequestID != *input.RequestID {
						continue
					}
					previousGo, err := json.Marshal(input)
					if err != nil {
						return result, err
					}
					if !backend.MatchBossSummonFingerprint(old.RequestFingerprint, fingerprint, legacyFingerprint, string(previousGo)) {
						return result, errors.New("requestId was already used for a different summon")
					}
					return fixtureSummonResult(raw, old.SessionID)
				}
			}
		}
		projectPath, err := fixtureBossPath(root, input.Project)
		if err != nil {
			return result, err
		}
		projects, _ := runtime.Sessions.CatalogSnapshot()
		var projectID string
		for _, project := range projects {
			if !filepath.IsAbs(project.Path) || project.FriendPeerID != nil {
				continue
			}
			path, err := fixtureBossPath(root, project.Path)
			if err == nil && path == projectPath {
				projectID = project.ID
				break
			}
		}
		if projectID == "" {
			return result, errors.New("fixture summon project is not registered")
		}
		var newOutcome *boss.NewSummonOutcome
		var validOutcome bool
		if input.OutcomeID == nil {
			var requested struct{ Outcome, SuccessCriteria string }
			if err := json.Unmarshal(input.NewOutcome, &requested); err != nil {
				return result, err
			}
			outcome, err := resourcebroker.NewReservationID()
			if err != nil {
				return result, err
			}
			newOutcome = &boss.NewSummonOutcome{ID: outcome, Outcome: requested.Outcome, SuccessCriteria: requested.SuccessCriteria}
			input.OutcomeID = &outcome
			validOutcome = strings.TrimSpace(requested.Outcome) != "" && (!input.FinishesOutcome || strings.TrimSpace(requested.SuccessCriteria) != "")
		} else {
			for _, item := range state.Outcomes {
				if item.ID == *input.OutcomeID {
					validOutcome = item.State == "open" && item.PlanID == nil && (!input.FinishesOutcome || strings.TrimSpace(item.SuccessCriteria) != "")
					break
				}
			}
		}

		if !validOutcome || (input.FinishesOutcome && input.AfterSuccess != nil) {
			return result, errors.New("fixture summon outcome is unavailable for this assignment")
		}
		personaID := state.EmployeePersonaID
		if input.PersonaID != nil {
			personaID = *input.PersonaID
		}
		var permissions json.RawMessage
		var pinned []string
		purpose := input.Purpose
		for _, persona := range state.Personas {
			if persona.ID != personaID || personaID == state.PersonaID {
				continue
			}
			permissions, pinned = persona.Permissions, persona.PinnedFiles
			if purpose == nil {
				purpose = persona.DefaultPurpose
			}
			break
		}
		if fixtureSummonNull(permissions) {
			return result, errors.New("fixture summon persona is unavailable")
		}
		if purpose == nil && input.AssignmentKind != nil {
			if *input.AssignmentKind == "implementation" {
				value := "building"
				purpose = &value
			} else if *input.AssignmentKind == "research" {
				value := "helping"
				purpose = &value
			}
		}
		if purpose == nil || (*purpose != "building" && *purpose != "helping") {
			return result, errors.New("fixture summon requires a resolved employee purpose")
		}
		id, err := resourcebroker.NewReservationID()
		if err != nil {
			return result, err
		}
		now := uint64(time.Now().Unix())
		assignment := map[string]any{"outcomeId": *input.OutcomeID, "finishesOutcome": input.FinishesOutcome}
		if len(input.Prerequisites) > 0 {
			assignment["prerequisites"] = input.Prerequisites
		}
		if !input.FinishesOutcome {
			intent := "Review the result and decide the next step."
			if input.AfterSuccess != nil && strings.TrimSpace(*input.AfterSuccess) != "" {
				intent = strings.TrimSpace(*input.AfterSuccess)
			}
			assignment["afterSuccess"] = intent
		}
		employee := map[string]any{"sessionId": id, "supervisorId": state.SessionID, "identity": map[string]string{"id": id, "name": "Worker " + id[:8], "avatarSeed": id}, "personaId": personaID,
			"jobTitle": input.JobTitle, "createdAt": now, "workGoal": input.WorkGoal, "purpose": *purpose, "permissions": permissions, "bossAuthority": input.BossAuthority,
			"needsAttention": input.NeedsAttention, "assignment": assignment}
		if len(pinned) > 0 {
			employee["pinnedFiles"] = pinned
		}
		if input.AssignmentKind != nil {
			employee["assignmentKind"] = *input.AssignmentKind
		}
		if !fixtureSummonNull(input.Icon) {
			employee["icon"] = input.Icon
		}
		if input.RequestID != nil {
			employee["requestId"], employee["requestFingerprint"] = *input.RequestID, fingerprint
		}
		ticket := map[string]any{"generation": 1, "provider": *input.Provider, "model": *input.Model, "project": projectPath, "prompt": input.Prompt, "outcomeId": *input.OutcomeID, "allowBurst": input.AllowBurst}
		if input.ReasoningEffort != nil {
			ticket["reasoningEffort"] = *input.ReasoningEffort
		}
		if input.Priority != nil {
			ticket["priority"] = *input.Priority
		}
		employeeJSON, err := json.Marshal(employee)
		if err != nil {
			return result, err
		}
		ticketJSON, err := json.Marshal(ticket)
		if err != nil {
			return result, err
		}
		mode := "ask"
		if *purpose == "building" && *input.Provider == "codex" {
			mode = "autoAcceptEdits"
		}
		configuration, err := json.Marshal(map[string]any{"type": "configuration", "configuration": map[string]any{"provider": *input.Provider, "options": map[string]any{"mode": mode, "model": input.Model, "reasoningEffort": input.ReasoningEffort}}, "auto_route": false})
		if err != nil {
			return result, err
		}
		configText := string(configuration)
		columns := storage.SessionColumns{ID: id, ProjectID: projectID, Title: input.JobTitle, Provider: *input.Provider, Model: input.Model, ReasoningEffort: input.ReasoningEffort,
			Status: "idle", CreatedAt: now, UpdatedAt: now, BossManaged: true, TaskConfiguration: &configText}
		fields, err := storage.ProjectSession(columns)
		if err != nil {
			return result, err
		}
		delete(fields, "detail_loaded")
		shellJSON, err := json.Marshal(fields)
		if err != nil {
			return result, err
		}
		var shell map[string]json.RawMessage
		if err = json.Unmarshal(shellJSON, &shell); err != nil {
			return result, err
		}
		_, err = runtime.EnqueueBossEmployee(ctx, db, gate, wake, employeeJSON, ticketJSON, newOutcome, columns, shell, func(ctx context.Context, conn *sql.Conn, current, _ json.RawMessage) error {
			if !bytes.Equal(current, raw) {
				return errors.New("fixture Boss state changed before summon")
			}
			var path string
			if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, projectID).Scan(&path); err != nil {
				return err
			}
			path, err := fixtureBossPath(root, path)
			if err != nil || path != projectPath {
				return errors.New("fixture summon project changed")
			}
			return nil
		})
		if err != nil {
			return result, err
		}
		observed, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return result, err
		}
		return fixtureSummonResult(observed, id)
	}}
}

func fixtureSummonNull(raw json.RawMessage) bool {
	return len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}

func fixtureSummonResult(raw json.RawMessage, id string) (backend.BossSummonResult, error) {
	view, err := boss.ReadSummonAdmission(raw, id)
	if err != nil {
		return backend.BossSummonResult{}, err
	}
	var employee struct {
		State   string
		Expired bool
		Ticket  *backend.BossSummonAdmission
	}
	if err = json.Unmarshal(view.Employee, &employee); err != nil {
		return backend.BossSummonResult{}, err
	}
	if employee.Expired {
		employee.State = "expired"
	}
	if employee.Ticket != nil {
		employee.Ticket.QueuePosition = view.QueuePosition
	}
	return backend.BossSummonResult{SessionID: id, State: employee.State, Admission: employee.Ticket}, nil
}
