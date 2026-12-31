//go:build darwin || linux

package boss

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func approvePlan(root, owner string, plan, op planFields, now uint64) error {
	revisions, err := continuityArray(plan, "approvedRevisions")
	if err != nil {
		return err
	}
	if len(revisions) != 0 {
		return planFailure("conflict", "plan is already approved; its captured revision is immutable")
	}
	if !continuityPresent(op["reviewed"]) {
		return planFailure("contentChanged", "approval requires the reviewed plan identity; reopen its preview and confirm")
	}
	review, err := continuityObject(op["reviewed"])
	if err != nil {
		return err
	}
	id, err := continuityUUID(plan, "id")
	if err != nil {
		return err
	}
	reviewedOwner, err := continuityUUID(review, "ownerId")
	if err != nil {
		return err
	}
	reviewedPlan, err := continuityUUID(review, "planId")
	if err != nil {
		return err
	}
	if owner != reviewedOwner || id != reviewedPlan {
		return planFailure("conflict", "reviewed plan identity changed; reopen the plan preview")
	}
	digest, err := continuityRequired[string](review, "contentDigest")
	if err != nil {
		return err
	}
	name, err := continuityRequired[string](plan, "planFile")
	if err != nil {
		return err
	}
	content, err := readPlanSnapshot(root, name)
	if err != nil {
		return planFailure("captureFailed", fmt.Sprintf("could not capture plan for approval: %v; restore the document and review it again", err))
	}
	sum := sha256.Sum256([]byte(content))
	if hex.EncodeToString(sum[:]) != digest {
		return planFailure("contentChanged", "plan changed since preview; review the refreshed document before approving")
	}
	if continuityPresent(plan["finalizedAt"]) {
		if continuityPresent(op["items"]) {
			return planFailure("conflict", "legacy reconfirmation preserves item state; update the work breakdown separately")
		}
	} else {
		if continuityPresent(op["items"]) {
			titles, err := continuityRequired[[]string](op, "items")
			if err != nil {
				return err
			}
			inputs := make([]map[string]string, len(titles))
			for i, title := range titles {
				inputs[i] = map[string]string{"title": title}
			}
			items, _ := json.Marshal(inputs)
			if err = editPlanItems(plan, planFields{"items": items}, "updatePlanItems", "user", int64(now)); err != nil {
				return err
			}
		}
		if err = recordPlanTransition(plan, "outcome", "approved", "user", int64(now)); err != nil {
			return err
		}
		plan["finalizedAt"], _ = json.Marshal(now)
	}
	revision, err := wireuuid.New()
	if err != nil {
		return err
	}
	plan["approvedRevisions"], err = json.Marshal([]any{map[string]any{"id": revision, "review": map[string]string{"ownerId": owner, "planId": id, "contentDigest": digest}, "approvedAt": now, "actor": "user", "content": content}})
	return err
}

func planHandoff(chat, task, file, idea string) (*storage.BossReport, error) {
	id, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	trigger, err := json.Marshal(map[string]string{"eventId": id, "employee": task, "employeeName": idea, "jobTitle": file, "kind": "planFinalized", "boundary": "opening"})
	if err != nil {
		return nil, err
	}
	text := fmt.Sprintf("Planning session \"%s\" (%s) finalized its design at %s — the document is approved and frozen. Immediately confirm to the human that you received the finalized plan, then coordinate its implementation from here: summon employees for the work and keep the human posted. The planning session stays open during its grace period to answer questions about the design.", idea, task, file)
	return &storage.BossReport{ID: id, Target: chat, Sender: task, Content: text, Trigger: trigger}, nil
}

func (g *PromptAuthorityGate) FinalizePlan(ctx context.Context, db *sql.DB, live *storage.LiveSessions, op planFields) (any, string, error) {
	name, err := continuityRequired[string](op, "planFile")
	if err != nil {
		return nil, "", errors.New("finalizePlan needs a plan file when it does not come from a planning session")
	}
	name, err = normalizePlanFile(name)
	if err != nil {
		return nil, "", err
	}
	lease, err := g.TryObserve()
	if err != nil {
		return nil, "", err
	}
	defer lease.Close()
	raw, rev, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, "", err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, "", err
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return nil, "", err
	}
	index, plan, err := findPlan(plans, name)
	if err != nil {
		return nil, "", err
	}
	task, err := continuityUUID(plan, "sessionId")
	if err != nil {
		return nil, "", err
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return nil, "", err
	}
	owner, err := continuityUUID(identity, "id")
	if err != nil {
		return nil, "", err
	}
	legacy := continuityPresent(plan["finalizedAt"])
	now := uint64(time.Now().Unix())
	if err = approvePlan(g.owner.Root(), owner, plan, op, now); err != nil {
		return nil, "", err
	}
	frozen, err := continuityRequired[uint64](plan, "finalizedAt")
	if err != nil {
		return nil, "", err
	}
	plans[index], err = json.Marshal(plan)
	if err != nil {
		return nil, "", err
	}
	state["planning"], err = json.Marshal(plans)
	if err != nil {
		return nil, "", err
	}
	if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
		return nil, "", err
	}
	next, err := json.Marshal(state)
	if err != nil {
		return nil, "", err
	}
	var report *storage.BossReport
	var chat string
	if !legacy {
		chat, err = optionalPlanUUID(state, "sessionId")
		if err != nil {
			return nil, "", err
		}
		if chat != "" {
			idea, err := continuityRequired[string](plan, "idea")
			if err != nil {
				return nil, "", err
			}
			report, err = planHandoff(chat, task, name, idea)
			if err != nil {
				return nil, "", err
			}
		}
	}
	commit := func(ctx context.Context, conn *sql.Conn) error {
		if chat != "" {
			if err := lease.EnsureCoordinatorInTransaction(ctx, conn, chat); err != nil {
				return err
			}
		}
		_, err := lease.SaveSnapshotInTransaction(ctx, conn, &rev, next)
		return err
	}
	row, err := live.Get(task)
	if err != nil {
		return nil, "", err
	}
	if legacy && row == nil {
		conn, err := db.Conn(ctx)
		if err != nil {
			return nil, "", err
		}
		defer conn.Close()
		if err = queueAttemptTransaction(ctx, conn, func() error { return commit(ctx, conn) }); err != nil {
			return nil, "", err
		}
	} else if err = live.CommitPlanApproval(ctx, task, name, frozen, now, legacy, report, commit); err != nil {
		return nil, "", err
	}
	return map[string]any{"type": "planFinalized", "sessionId": task, "planFile": name, "finalizedAt": frozen}, chat, nil
}
