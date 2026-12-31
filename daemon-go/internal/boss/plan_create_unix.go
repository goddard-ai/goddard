//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (p *PlanRequest) Prepare(root string) error {
	p.Title, p.Prompt = strings.TrimSpace(p.Title), strings.TrimSpace(p.Prompt)
	if p.Title == "" {
		return errors.New("a planning session needs a title")
	}
	if p.Prompt == "" {
		return errors.New("a planning session needs the user prompt that prompted it")
	}
	file, err := normalizePlanFile(p.PlanFile)
	if err != nil {
		return err
	}
	p.PlanFile = file
	p.Prompt += "\n\n" + localization.Render("boss.plan_seed_opener", map[string]string{"path": file}) + "\n\n" + PlanStorageContext(filepath.Join(root, "boss", "files"), file)
	if p.Provider == nil {
		provider := "codex"
		p.Provider = &provider
	}
	if !storage.StableProviderSupported(*p.Provider) {
		return errors.New("planning provider is unavailable")
	}
	if p.Model == nil && *p.Provider == "codex" {
		model := "gpt-6.1-sol"
		p.Model = &model
	}
	if p.Model != nil {
		model := strings.TrimSpace(*p.Model)
		if model == "" || model == "default" {
			p.Model = nil
		} else {
			p.Model = &model
		}
	}
	if p.ReasoningEffort == nil {
		effort := "medium"
		p.ReasoningEffort = &effort
	}
	return nil
}

// CreatePlan commits the roster and the seed queue in the same write reservation.
// expected binds the sender and project used to construct the session.
func (l *PromptAuthorityLease) CreatePlan(ctx context.Context, conn *sql.Conn, caller, task string, p PlanRequest, raw json.RawMessage, expected *int64, shell SessionWrite) error {
	return queueAttemptTransaction(ctx, conn, func() error {
		if caller != "" {
			if err := l.EnsureBossAuthorityInTransaction(ctx, conn, caller, "only the boss can start a planning session"); err != nil {
				return err
			}
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		var plans []json.RawMessage
		if data := state["planning"]; len(data) > 0 {
			if err = json.Unmarshal(data, &plans); err != nil {
				return err
			}
		}
		for _, entry := range plans {
			var plan struct{ PlanFile string }
			if err = json.Unmarshal(entry, &plan); err != nil {
				return err
			}
			name, err := normalizePlanFile(plan.PlanFile)
			if err != nil {
				return err
			}
			if name == p.PlanFile {
				return fmt.Errorf("a plan named %s already exists", name)
			}
		}
		if err = validatePersonaPin(l.owner.Root(), p.PlanFile); err != nil {
			return err
		}
		id, err := resourcebroker.NewReservationID()
		if err != nil {
			return err
		}
		entry, err := json.Marshal(map[string]any{"id": id, "sessionId": task, "planFile": p.PlanFile, "idea": p.Title, "approvedRevisions": []any{}})
		if err != nil {
			return err
		}
		state["planning"], err = json.Marshal(append(plans, entry))
		if err != nil {
			return err
		}
		if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
			return err
		}
		next, err := json.Marshal(state)
		if err != nil {
			return err
		}
		if _, err = l.SaveSnapshotInTransaction(ctx, conn, expected, next); err != nil {
			return err
		}
		return shell(ctx, conn)
	})
}
