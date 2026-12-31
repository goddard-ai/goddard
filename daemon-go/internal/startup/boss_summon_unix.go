//go:build darwin || linux

package startup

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
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type bossSummonState struct {
	boss.CoordinatorRoster
	PersonaID, EmployeePersonaID string
	Personas                     []struct {
		ID             string
		DefaultPurpose *string
		Permissions    json.RawMessage
		PinnedFiles    []string
		Icon           json.RawMessage
	}
	Employees, RetiredEmployees []struct {
		SessionID, RequestID, RequestFingerprint string
	}
	Outcomes []struct {
		ID, State, SuccessCriteria string
		PlanID                     *string
	}
}

// BossSummon admits Boss assignments through
// the shared transaction and verifies their project using daemon policy.
func BossSummon(db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, wake func(), validatePath func(string) (string, error)) *backend.BossSummonBackend {
	var mu sync.Mutex
	return &backend.BossSummonBackend{Enabled: func(context.Context) bool { return true }, Submit: func(ctx context.Context, caller string, input backend.BossSummonRequest) (backend.BossSummonResult, error) {
		var result backend.BossSummonResult
		assistant := input.WorkGoal == "assistant"
		if (!assistant && input.WorkGoal != "actor") || input.GroupID != nil {
			return result, errors.New("Boss summon requires an individual Actor or Assistant")
		}
		workspace := "local"
		if input.Workspace != nil {
			workspace = *input.Workspace
		}
		if workspace != "adopt" && input.AdoptWorktree != nil {
			return result, errors.New("adoptWorktree only applies to adopt workspaces")
		}
		switch workspace {
		case "local":
		case "worktree":
			if input.BaseBranch == nil {
				return result, errors.New("worktree requires a base branch")
			}
			base := strings.TrimSpace(*input.BaseBranch)
			if base == "" || strings.HasPrefix(base, "-") || strings.ContainsRune(base, 0) {
				return result, errors.New("invalid worktree base branch")
			}
		case "adopt":
			if input.AdoptWorktree == nil || !filepath.IsAbs(*input.AdoptWorktree) {
				return result, errors.New("adopt requires an absolute worktree path")
			}
		default:
			return result, errors.New("unknown Boss workspace")
		}
		if assistant {
			if workspace != "local" || input.Plan != nil || input.Item != nil || input.OutcomeID != nil || !summonNull(input.NewOutcome) || input.BossAuthority ||
				input.FinishesOutcome || input.AfterSuccess != nil || len(input.Prerequisites) > 0 {
				return result, errors.New("Boss Assistant requires local read-only Codex without an outcome")
			}
		} else if (input.OutcomeID == nil) == summonNull(input.NewOutcome) {
			return result, errors.New("Boss Actor requires exactly one outcome")
		}
		mu.Lock()
		defer mu.Unlock()
		raw, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return result, err
		}
		var state bossSummonState
		if len(raw) == 0 || json.Unmarshal(raw, &state) != nil {
			return result, errors.New("open the boss before summoning employees")
		}
		supervisor := caller
		if supervisor == "" {
			supervisor = state.SessionID
		}
		if supervisor == "" {
			return result, errors.New("open the boss before summoning employees")
		}
		personaID := state.EmployeePersonaID
		if input.PersonaID != nil {
			personaID = *input.PersonaID
		}
		var delegation *boss.Delegation
		if supervisor != state.SessionID {
			if assistant {
				return result, errors.New("only Boss can summon an Assistant")
			}
			if state.PlanFile(supervisor) == "" {
				delegation, err = boss.EmployeeDelegation(ctx, raw, supervisor, personaID, input.BossAuthority)
				if err != nil {
					return result, err
				}
			}
		}
		resources := resourcebroker.ResourceSet{Exclusive: []string{}}
		if !summonNull(input.Resources) {
			resources, err = resourcebroker.DecodeResourceSet(input.Resources)
			if err != nil {
				return result, err
			}
			input.Resources, err = json.Marshal(resources)
			if err != nil {
				return result, err
			}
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
					return BossSummonView(raw, old.SessionID)
				}
			}
		}
		if err = broker.ValidateAdmission(resources); err != nil {
			return result, err
		}
		projectPath, err := validatePath(input.Project)
		if err != nil {
			return result, err
		}
		projects, _ := runtime.Sessions.CatalogSnapshot()
		var projectID string
		for _, project := range projects {
			if !filepath.IsAbs(project.Path) || project.FriendPeerID != nil {
				continue
			}
			path, err := validatePath(project.Path)
			if err == nil && path == projectPath {
				projectID = project.ID
				break
			}
		}
		if projectID == "" {
			return result, errors.New("Boss summon project is not registered")
		}
		var attached *string
		var newOutcome *boss.NewSummonOutcome
		var validOutcome = assistant
		if !assistant && input.OutcomeID == nil {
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
		} else if !assistant {
			for _, item := range state.Outcomes {
				if item.ID == *input.OutcomeID {
					attached = item.PlanID
					validOutcome = item.State == "open" && (!input.FinishesOutcome || strings.TrimSpace(item.SuccessCriteria) != "")
					break
				}
			}
		}

		binding, err := boss.SelectPlanBinding(raw, input.Plan, attached, input.Item, input.AssignmentKind)
		if err != nil {
			return result, err
		}
		selection, err := runtime.ResolveBossSelection(ctx, supervisor, projectPath, input)
		if err != nil {
			return result, err
		}
		if assistant && selection.Provider != "codex" {
			return result, errors.New("Boss Assistant requires local read-only Codex")
		}
		input.Provider, input.Model = &selection.Provider, &selection.Model
		input.ReasoningEffort = nil
		if selection.Effort != "" {
			input.ReasoningEffort = &selection.Effort
		}
		if binding != nil && (input.AssignmentKind == nil || *input.AssignmentKind != "research") && *input.Provider != "codex" && *input.Provider != "devin" {
			return result, &boss.PlanBindingError{Kind: "deliveryUnsupported", Detail: "Implementation blocked: this runtime cannot accept the complete approved plan. Choose a supported runtime, then retry."}
		}
		if !validOutcome || (input.FinishesOutcome && input.AfterSuccess != nil) {
			return result, errors.New("Boss summon outcome is unavailable for this assignment")
		}
		if state.EmployeePersonaID == "" {
			return result, errors.New("the Employee base persona is unresolved")
		}
		if utf8.RuneCountInString(input.JobTitle) > 100 || strings.TrimSpace(input.JobTitle) == "" {
			return result, errors.New("name must contain 1–100 characters")
		}
		icon := input.Icon
		var permissions json.RawMessage
		var pinned []string
		purpose := input.Purpose
		if assistant {
			helping := "helping"
			purpose = &helping
		}
		for _, persona := range state.Personas {
			if persona.ID != personaID || personaID == state.PersonaID {
				continue
			}
			permissions, pinned = persona.Permissions, persona.PinnedFiles
			if summonNull(icon) {
				icon = persona.Icon
			}
			if purpose == nil {
				purpose = persona.DefaultPurpose
			}
			break
		}
		if summonNull(permissions) {
			return result, errors.New("Boss summon persona is unavailable")
		}
		permissions, err = gate.SummonPermissions(permissions, input.Permissions, assistant)
		if err != nil {
			return result, err
		}
		if delegation != nil {
			permissions, pinned, err = delegation.Restrict(permissions, pinned)
			if err != nil {
				return result, err
			}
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
			return result, errors.New("Boss summon requires a resolved employee purpose")
		}
		id, err := resourcebroker.NewReservationID()
		if err != nil {
			return result, err
		}
		var adoptionSource string
		if workspace == "adopt" {
			adoptionSource, err = runtime.ResolveBossAdoptionOwner(id, *input.AdoptWorktree)
			if err != nil {
				return result, err
			}
		}
		identity, cursor, err := boss.NextEmployeeIdentity(raw, id)
		if err != nil {
			return result, err
		}
		now := uint64(time.Now().Unix())
		employee := map[string]any{"sessionId": id, "supervisorId": supervisor, "identity": identity, "personaId": personaID,
			"jobTitle": strings.TrimSpace(input.JobTitle), "createdAt": now, "workGoal": input.WorkGoal, "purpose": *purpose, "permissions": permissions, "bossAuthority": input.BossAuthority,
			"needsAttention": input.NeedsAttention}
		if !assistant {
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
			employee["assignment"] = assignment
		}
		if len(pinned) > 0 {
			employee["pinnedFiles"] = pinned
		}
		if binding != nil {
			employee["planId"], employee["planBinding"] = binding.PlanID, binding
			if input.Item != nil {
				employee["itemId"] = *input.Item
			}
		}
		if assistant {
			employee["assignmentKind"] = "research"
		} else if input.AssignmentKind != nil {
			employee["assignmentKind"] = *input.AssignmentKind
		}
		if !summonNull(icon) {
			var value string
			if json.Unmarshal(icon, &value) != nil || !storage.ValidEmployeeIcon(value) {
				return result, errors.New("icon is not in the employee icon set")
			}
			employee["icon"] = value
		}
		if input.RequestID != nil {
			employee["requestId"], employee["requestFingerprint"] = *input.RequestID, fingerprint
		}
		ticket := map[string]any{"resources": resources, "generation": 1, "provider": *input.Provider, "model": *input.Model, "project": projectPath, "prompt": input.Prompt, "allowBurst": input.AllowBurst}
		if input.Workspace != nil {
			ticket["workspace"] = workspace
		}
		if workspace == "worktree" {
			ticket["baseBranch"] = strings.TrimSpace(*input.BaseBranch)
		}
		if workspace == "adopt" {
			ticket["adoptWorktree"] = *input.AdoptWorktree
		}
		if assistant {
			conn, err := db.Conn(ctx)
			if err != nil {
				return result, err
			}
			origin, originErr := boss.AssistantOriginInTransaction(ctx, conn, state.SessionID)
			if err := errors.Join(originErr, conn.Close()); err != nil {
				return result, err
			}
			ticket["assistantPrompt"] = origin
		} else {
			ticket["outcomeId"] = *input.OutcomeID
		}
		if input.ReasoningEffort != nil {
			ticket["reasoningEffort"] = *input.ReasoningEffort
		}
		if selection.ServiceTier != nil {
			ticket["serviceTier"] = *selection.ServiceTier
		}
		if selection.ContextWindow != nil {
			ticket["contextWindow"] = *selection.ContextWindow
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
		options := map[string]any{"mode": selection.Mode, "model": input.Model, "reasoningEffort": input.ReasoningEffort, "serviceTier": selection.ServiceTier, "contextWindow": selection.ContextWindow}
		configuration, err := json.Marshal(map[string]any{
			"type": "configuration", "auto_route": false, "route_decision": selection.Route,
			"configuration": map[string]any{"provider": selection.Provider, "options": options},
		})
		if err != nil {
			return result, err
		}
		configText := string(configuration)
		columns := storage.SessionColumns{ID: id, ProjectID: projectID, Title: identity.Name, Provider: *input.Provider, Model: input.Model, ReasoningEffort: input.ReasoningEffort,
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
		_, err = runtime.EnqueueBossEmployee(ctx, db, gate, wake, caller, employeeJSON, ticketJSON, boss.SummonUpdates{Outcome: newOutcome, NameCursor: &cursor}, columns, shell, func(ctx context.Context, conn *sql.Conn, current, _ json.RawMessage) error {
			if !bytes.Equal(current, raw) {
				return errors.New("Boss state changed before summon")
			}
			var path string
			if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, projectID).Scan(&path); err != nil {
				return err
			}
			path, err := validatePath(path)
			if err != nil || path != projectPath {
				return errors.New("Boss summon project changed")
			}
			if adoptionSource != "" {
				return backend.CheckBossAdoptionInTransaction(ctx, conn, adoptionSource, projectID, projectPath, *input.AdoptWorktree)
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
		return BossSummonView(observed, id)
	}}
}

func summonNull(raw json.RawMessage) bool {
	return len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}
