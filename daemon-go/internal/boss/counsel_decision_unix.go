//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func approvalPrompt(id, title string, revision uint64) string {
	return fmt.Sprintf("The human approved recommendation %s \"%s\" at revision %d. Deliver its approved message to Boss now with `goddard-agent boss counsel send %s --revision %d` — the instruction is fixed by the approval; do not reword it, send it to anyone else, or send anything else.", id, title, revision, id, revision)
}

func pendingAdvice(raw json.RawMessage, action planFields) (string, planFields, []planFields, planFields, error) {
	fields, err := CounselState(raw, "")
	if err != nil {
		return "", nil, nil, nil, err
	}
	task, err := continuityUUID(fields, "sessionId")
	if err != nil {
		return "", nil, nil, nil, errors.New("open Counsel first")
	}
	records, err := continuityRequired[[]planFields](fields, "recommendations")
	if err != nil {
		return "", nil, nil, nil, err
	}
	record, status, err := currentRecommendation(records, action)
	if err != nil {
		return "", nil, nil, nil, err
	}
	if status != "proposed" && status != "later" {
		return "", nil, nil, nil, errors.New("recommendation has already been resolved")
	}
	return task, fields, records, record, nil
}

type CounselNoteCommit func(context.Context, storage.CounselNote, func(context.Context, *sql.Conn) error) error

// DecideCounsel opens the destination before taking the write lease. Opening
// can change the roster, so check the displayed revision again afterwards.
func (g *PromptAuthorityGate) DecideCounsel(ctx context.Context, db *sql.DB, caller string, action planFields, open func(string) error, write CounselNoteCommit) (json.RawMessage, error) {
	if caller != "" {
		return nil, errors.New("only the human can approve, defer, or dismiss Counsel recommendations")
	}
	decision, err := continuityRequired[string](action, "decision")
	if err != nil {
		return nil, err
	}
	var opened string
	if decision == "approve" {
		raw, _, err := ReadSnapshot(ctx, db)
		if err != nil {
			return nil, err
		}
		opened, _, _, _, err = pendingAdvice(raw, action)
		if err != nil {
			return nil, err
		}
		if err = open(opened); err != nil {
			return nil, err
		}
	}
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	task, fields, records, record, err := pendingAdvice(raw, action)
	if err != nil {
		return nil, err
	}
	title, err := continuityRequired[string](record, "title")
	if err != nil {
		return nil, err
	}
	note := storage.CounselNote{Session: task, Now: uint64(time.Now().Unix())}
	var status string
	switch decision {
	case "approve":
		if opened != task {
			return nil, errors.New("the Counsel conversation has changed")
		}
		if _, err = continuityUUID(state, "sessionId"); err != nil {
			return nil, errors.New("Boss chat is unavailable")
		}
		id, _ := continuityUUID(record, "id")
		approved, _ := continuityRequired[uint64](record, "revision")
		record["approvedRevision"] = record["revision"]
		status = "approved"
		note.Text = "Approved — delivering to Boss through Counsel: " + title
		note.Resume = approvalPrompt(id, title, approved)
	case "later":
		status = "later"
		note.Text = "Saved for later: " + title
	case "dismiss":
		status = "dismissed"
		note.Text = "Dismissed: " + title
	default:
		return nil, errors.New("invalid Counsel decision")
	}
	if err = advanceRecommendation(record, status, note.Now); err != nil {
		return nil, err
	}
	result, err := saveRecommendations(state, fields, records)
	if err != nil {
		return nil, err
	}
	err = write(ctx, note, func(ctx context.Context, conn *sql.Conn) error {
		_, err := lease.SaveSnapshotInTransaction(ctx, conn, &revision, result)
		return err
	})
	if err != nil {
		return nil, err
	}
	return result, nil
}

// AuthorizeCounselQueue compares the entire parked message against the
// approval, both before a cold launch and inside the transcript write.
func AuthorizeCounselQueue(ctx context.Context, conn *sql.Conn, task string, prompt storage.SubmittedPrompt) (bool, error) {
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		return false, err
	}
	if prompt.SentByTask != nil {
		return checkBossInstruction(raw, task, prompt)
	}
	counsel, err := CounselState(raw, "")
	if err != nil {
		return false, err
	}
	session, err := optionalPlanUUID(counsel, "sessionId")
	if err != nil || session == "" || session != task || prompt.SentByTask != nil || !prompt.Hidden || len(prompt.ReportTrigger) > 0 {
		return false, err
	}
	records, err := continuityRequired[[]planFields](counsel, "recommendations")
	if err != nil {
		return false, err
	}
	for _, record := range records {
		if string(record["status"]) != `"approved"` {
			continue
		}
		revision, err := continuityRequired[uint64](record, "approvedRevision")
		if err != nil {
			return false, err
		}
		id, err := continuityUUID(record, "id")
		if err != nil {
			return false, err
		}
		title, err := continuityRequired[string](record, "title")
		if err != nil {
			return false, err
		}
		if prompt.Message == approvalPrompt(id, title, revision) {
			return true, nil
		}
	}
	return false, nil
}
