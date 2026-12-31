//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type planFields = map[string]json.RawMessage

// EditRoster returns the committed snapshot so callers project precisely the
// revision they changed, even if another edit arrives before the reply.
func (g *PromptAuthorityGate) EditRoster(ctx context.Context, db *sql.DB, caller string, op planFields, fresh func() (json.RawMessage, error)) (json.RawMessage, error) {
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	var next json.RawMessage
	err = queueAttemptTransaction(ctx, conn, func() error {
		actor := "user"
		if caller != "" {
			if err := lease.EnsureBossAuthorityInTransaction(ctx, conn, caller, "only the boss or a human can change personas and Boss files"); err != nil {
				return err
			}
			actor = "boss"
		}
		raw, rev, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		kind, err := continuityRequired[string](op, "type")
		if err != nil {
			return err
		}
		expected := &rev
		if len(raw) == 0 && (kind == "counsel" || kind == "markGoalsViewed" || kind == "upsertPersona" || kind == "createOutcome" || kind == "rename" || kind == "regenerateAvatar" || kind == "setAvatarStyle") && caller == "" && fresh != nil {
			raw, err = fresh()
			if err != nil {
				return err
			}
			expected = nil
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		now := time.Now().Unix()
		var publish func() error
		switch kind {
		case "counsel":
			err = editCounselIdentity(state, op["action"], caller)
		case "markGoalsViewed":
			state["goalsViewedAt"], err = json.Marshal(now)
		case "markEmployeeViewed", "setEmployeeAttention":
			err = editEmployeeAttention(state, op, kind, now)
		case "personaDefault":
			publish, err = editPersonaDefault(g.owner.Root(), state, op, caller, now)
		case "upsertPersona":
			publish, err = upsertPersona(g.owner.Root(), state, op)
		case "deletePersona":
			err = deletePersona(state, op)
		case "setEmployeeIcon", "rename", "renameEmployee", "regenerateAvatar", "setAvatarStyle":
			err = editIdentity(state, op, kind, caller)
		case "createOutcome", "setOutcomeWaiting", "attachPlan", "setOutcomeState", "resolveHandoff":
			err = editOutcome(state, op, kind, actor, uint64(now))
		default:
			err = editPlan(state, op, actor, now)
		}
		if err != nil {
			return err
		}
		if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
			return err
		}
		next, err = json.Marshal(state)
		if err != nil {
			return err
		}
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, expected, next)
		if err == nil && publish != nil {
			return publish()
		}
		return err
	})
	if err != nil {
		return nil, err
	}
	return next, nil
}

func editEmployeeAttention(state, op planFields, kind string, now int64) error {
	session, err := continuityUUID(op, "sessionId")
	if err != nil {
		return err
	}
	var needsAttention bool
	if kind == "setEmployeeAttention" {
		needsAttention, err = continuityRequired[bool](op, "needsAttention")
		if err != nil {
			return err
		}
	}
	return updateRosterEmployees(state, session, true, func(row planFields) error {
		if kind == "markEmployeeViewed" {
			row["attentionViewedAt"], _ = json.Marshal(now)
		} else {
			row["needsAttention"] = op["needsAttention"]
			if needsAttention {
				delete(row, "attentionViewedAt")
			}
		}
		return nil
	})
}

func editPlan(state, op planFields, actor string, now int64) error {
	ref, err := continuityRequired[string](op, "plan")
	if err != nil {
		return err
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return err
	}
	index, plan, err := findPlan(plans, ref)
	if err != nil {
		return err
	}
	file, err := continuityRequired[string](plan, "planFile")
	if err != nil {
		return err
	}
	current, err := planStringDefault(plan, "outcome", "approved")
	if err != nil {
		return err
	}
	finalized := continuityPresent(plan["finalizedAt"])
	kind, err := continuityRequired[string](op, "type")
	if err != nil {
		return err
	}
	if kind == "setPlanOutcome" {
		next, err := continuityRequired[string](op, "outcome")
		if err != nil {
			return err
		}
		if !finalized {
			return fmt.Errorf("plan %s is still in planning; it has no outcome to set", file)
		}
		if next == current {
			return fmt.Errorf("plan %s is already %s", file, next)
		}
		closePlan := current == "approved" && (next == "completed" || next == "abandoned")
		reopen := (current == "completed" || current == "abandoned") && next == "approved"
		if !closePlan && !reopen {
			return fmt.Errorf("plan %s is %s; reopen it before setting another outcome", file, current)
		}
		if err = recordPlanTransition(plan, "outcome", next, actor, now); err != nil {
			return err
		}
	} else {
		if finalized && current != "approved" {
			return fmt.Errorf("plan %s is %s; reopen it to reshape its work", file, current)
		}
		if err = editPlanItems(plan, op, kind, actor, now); err != nil {
			return err
		}
	}
	plans[index], err = json.Marshal(plan)
	if err != nil {
		return err
	}
	state["planning"], err = json.Marshal(plans)
	return err
}

func recordPlanTransition(record planFields, key, value, actor string, now int64) error {
	history, err := continuityArray(record, "history")
	if err != nil {
		return err
	}
	transition, err := json.Marshal(map[string]any{key: value, "at": now, "actor": actor})
	if err != nil {
		return err
	}
	record[key], _ = json.Marshal(value)
	record["history"], err = json.Marshal(append(history, transition))
	return err
}

func setItemState(item planFields, next, actor string, now int64) error {
	if next != "toDo" && next != "done" && next != "dropped" {
		return errors.New("invalid plan item state")
	}
	current, err := planStringDefault(item, "state", "toDo")
	if err != nil || current == next {
		return err
	}
	return recordPlanTransition(item, "state", next, actor, now)
}

func editPlanItems(plan, op planFields, kind, actor string, now int64) error {
	var items []planFields
	if raw := plan["items"]; raw != nil && json.Unmarshal(raw, &items) != nil {
		return errors.New("invalid plan items")
	}
	byID := make(map[string]planFields, len(items))
	order := make([]string, 0, len(items))
	for _, item := range items {
		id, err := continuityUUID(item, "id")
		if err != nil {
			return err
		}
		if byID[id] != nil {
			return errors.New("duplicate plan item")
		}
		byID[id] = item
		order = append(order, id)
	}
	switch kind {
	case "setPlanItemState":
		id, err := continuityUUID(op, "item")
		if err != nil {
			return err
		}
		if byID[id] == nil {
			return fmt.Errorf("unknown work item %s", id)
		}
		next, err := continuityRequired[string](op, "state")
		if err != nil {
			return err
		}
		if err = setItemState(byID[id], next, actor, now); err != nil {
			return err
		}
	case "updatePlanItems":
		inputs, err := continuityRequired[[]planFields](op, "items")
		if err != nil {
			return err
		}
		items = make([]planFields, 0, len(inputs))
		kept := map[string]bool{}
		for _, input := range inputs {
			title, err := continuityRequired[string](input, "title")
			title = strings.TrimSpace(title)
			if err != nil || title == "" {
				return errors.New("work item titles cannot be empty")
			}
			id, err := optionalPlanUUID(input, "id")
			if err != nil {
				return err
			}
			item := byID[id]
			if id == "" {
				id, err = wireuuid.New()
				if err != nil {
					return err
				}
				item = planFields{"state": json.RawMessage(`"toDo"`)}
				item["id"], _ = json.Marshal(id)
			} else if item == nil {
				return fmt.Errorf("unknown work item %s", id)
			}
			if kept[id] {
				return fmt.Errorf("work item %s is listed twice", id)
			}
			kept[id] = true
			item["title"], _ = json.Marshal(title)
			items = append(items, item)
		}
		// Omitted items remain addressable by assignments, in their prior order.
		for _, id := range order {
			if !kept[id] {
				item := byID[id]
				if err := setItemState(item, "dropped", actor, now); err != nil {
					return err
				}
				items = append(items, item)
			}
		}
	default:
		return errors.New("invalid plan edit")
	}
	if len(items) == 0 {
		delete(plan, "items")
		return nil
	}
	raw, err := json.Marshal(items)
	plan["items"] = raw
	return err
}
