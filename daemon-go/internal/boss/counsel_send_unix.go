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

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type CounselDeliver func(context.Context, storage.BossReport, func(context.Context, *sql.Conn) error) error

func approvedInstruction(record planFields, session string) (string, error) {
	title, err := continuityRequired[string](record, "title")
	if err != nil {
		return "", err
	}
	reason, err := continuityRequired[string](record, "reason")
	if err != nil {
		return "", err
	}
	text, err := continuityRequired[string](record, "instruction")
	if err != nil {
		return "", err
	}
	sources, err := continuityRequired[[]counselSource](record, "sources")
	if err != nil || len(sources) < 1 || len(sources) > 5 {
		return "", errors.New("invalid Counsel source evidence")
	}
	links := make([]string, len(sources))
	for i, source := range sources {
		id, err := wireuuid.Normalize(source.SessionID)
		if err != nil {
			return "", err
		}
		links[i] = "[Session](goddard://task/" + id + ")"
	}
	return fmt.Sprintf("Human-approved Counsel recommendation: %s\n\n%s\n\nWhy now: %s\n\nApproved in [Counsel](goddard://task/%s). Supporting sessions: %s.\nCarry out this approved instruction and report the result here.", title, text, reason, session, strings.Join(links, ", ")), nil
}

func approvedRecord(records []planFields, id string) (planFields, error) {
	for _, record := range records {
		key, err := continuityUUID(record, "id")
		if err != nil {
			return nil, err
		}
		if key == id {
			if _, err = continuityRequired[uint64](record, "approvedRevision"); err != nil {
				return nil, errors.New("only a human-approved recommendation can be sent to Boss")
			}
			return record, nil
		}
	}
	return nil, errors.New("unknown Counsel recommendation")
}

func checkBossInstruction(raw json.RawMessage, task string, prompt storage.SubmittedPrompt) (bool, error) {
	if prompt.Hidden || prompt.SentByTask == nil || len(prompt.ReportTrigger) > 0 {
		return false, nil
	}
	var doc CoordinatorRoster
	if err := json.Unmarshal(raw, &doc); err != nil {
		return false, err
	}
	if doc.SessionID != task || doc.Counsel.SessionID == "" || doc.Counsel.SessionID != *prompt.SentByTask || doc.Counsel.SessionID == task {
		return false, nil
	}
	fields, err := CounselState(raw, *prompt.SentByTask)
	if err != nil {
		return false, err
	}
	records, err := continuityRequired[[]planFields](fields, "recommendations")
	if err != nil {
		return false, err
	}
	record, err := approvedRecord(records, prompt.MessageID)
	if err != nil {
		return false, nil
	}
	target, err := continuityUUID(record, "bossSessionId")
	if err != nil || target != task || string(record["status"]) != `"deliveryPending"` {
		return false, nil
	}
	expected, err := approvedInstruction(record, doc.Counsel.SessionID)
	return err == nil && expected == prompt.Message, err
}

// SendCounsel accepts only the record ID and approved revision. The content
// and target come exclusively from the current roster. A retry checks the
// original transcript and queue before allowing a new mirror.
func (g *PromptAuthorityGate) SendCounsel(ctx context.Context, db *sql.DB, caller string, action planFields, deliver CounselDeliver) (json.RawMessage, error) {
	if caller == "" {
		return nil, errors.New("only Counsel can deliver an approved recommendation")
	}
	id, err := continuityUUID(action, "id")
	if err != nil {
		return nil, err
	}
	approved, err := continuityRequired[uint64](action, "expectedRevision")
	if err != nil {
		return nil, err
	}
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	raw, rev, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	fields, err := CounselState(raw, caller)
	if err != nil {
		return nil, err
	}
	records, err := continuityRequired[[]planFields](fields, "recommendations")
	if err != nil {
		return nil, err
	}
	record, err := approvedRecord(records, id)
	if err != nil {
		return nil, err
	}
	version, err := continuityRequired[uint64](record, "approvedRevision")
	if err != nil || version != approved {
		return nil, errors.New("recommendation revision does not match the approved one")
	}
	status, err := continuityRequired[string](record, "status")
	if err != nil {
		return nil, err
	}
	switch status {
	case "sent", "completed":
		return raw, nil
	case "approved", "deliveryFailed", "deliveryPending":
	default:
		return nil, errors.New("only a human-approved recommendation can be sent to Boss")
	}
	target, err := continuityUUID(state, "sessionId")
	if err != nil || target == caller {
		return nil, errors.New("Boss chat is unavailable")
	}
	prompt, err := approvedInstruction(record, caller)
	if err != nil {
		return nil, err
	}
	prior, err := optionalPlanUUID(record, "bossSessionId")
	if err != nil {
		return nil, err
	}
	if prior != "" && prior != target {
		return nil, errors.New("previous Counsel delivery needs reconciliation after rotation")
	}
	var landed, queued bool
	err = db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM messages WHERE id=? AND session_id=?),
 EXISTS(SELECT 1 FROM session_details d,json_each(d.data,'$.queued_messages') q WHERE d.session_id=? AND json_extract(q.value,'$.id')=?)`, id, target, target, id).Scan(&landed, &queued)
	if err != nil {
		return nil, err
	}
	if status == "deliveryPending" && (landed || queued) {
		return raw, nil
	}
	if err = advanceRecommendation(record, "deliveryPending", uint64(time.Now().Unix())); err != nil {
		return nil, err
	}
	record["bossSessionId"], _ = json.Marshal(target)
	record["deliveryError"] = json.RawMessage("null")
	result, err := saveRecommendations(state, fields, records)
	if err != nil {
		return nil, err
	}
	save := func(ctx context.Context, conn *sql.Conn) error {
		if err := lease.EnsureCoordinatorInTransaction(ctx, conn, target); err != nil {
			return err
		}
		_, err := lease.SaveSnapshotInTransaction(ctx, conn, &rev, result)
		return err
	}
	if landed || queued {
		conn, err := db.Conn(ctx)
		if err != nil {
			return nil, err
		}
		defer conn.Close()
		err = queueAttemptTransaction(ctx, conn, func() error { return save(ctx, conn) })
		return result, err
	}
	msg := storage.BossReport{Target: target, Sender: caller, ID: id, Content: prompt}
	if err = deliver(ctx, msg, save); err != nil {
		return nil, err
	}
	return result, nil
}

// ReconcileCounselDelivery is also run after a restart. Only an exact user
// transcript row with the original sender certifies delivery of a mirror.
func (g *PromptAuthorityGate) ReconcileCounselDelivery(ctx context.Context, db *sql.DB, raw json.RawMessage, write CounselNoteCommit) (json.RawMessage, error) {
	var doc struct {
		Counsel struct {
			SessionID       string
			Recommendations []struct{ ID, Status, BossSessionID string }
		}
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return nil, err
	}
	for _, item := range doc.Counsel.Recommendations {
		if item.Status != "deliveryPending" || item.BossSessionID == "" {
			continue
		}
		var content string
		err := db.QueryRowContext(ctx, `SELECT content FROM messages WHERE id=? AND session_id=? AND sent_by_task=? AND role='user' AND COALESCE(hidden,0)=0`, item.ID, item.BossSessionID, doc.Counsel.SessionID).Scan(&content)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			return nil, err
		}
		lease, err := g.TryObserve()
		if err != nil {
			return nil, err
		}
		defer lease.Close()
		current, rev, err := ReadSnapshot(ctx, db)
		if err != nil {
			return nil, err
		}
		state, err := continuityObject(current)
		if err != nil {
			return nil, err
		}
		fields, err := CounselState(current, doc.Counsel.SessionID)
		if err != nil {
			return nil, err
		}
		records, err := continuityRequired[[]planFields](fields, "recommendations")
		if err != nil {
			return nil, err
		}
		record, err := approvedRecord(records, item.ID)
		if err != nil {
			return nil, err
		}
		target, err := continuityUUID(record, "bossSessionId")
		if err != nil {
			return nil, err
		}
		if target != item.BossSessionID || string(record["status"]) != `"deliveryPending"` {
			return current, nil
		}
		expected, err := approvedInstruction(record, doc.Counsel.SessionID)
		if err != nil || expected != content {
			return nil, errors.New("Counsel delivery does not match approved instruction")
		}
		title, _ := continuityRequired[string](record, "title")
		instruction, _ := continuityRequired[string](record, "instruction")
		now := uint64(time.Now().Unix())
		if err = advanceRecommendation(record, "sent", now); err != nil {
			return nil, err
		}
		result, err := saveRecommendations(state, fields, records)
		if err != nil {
			return nil, err
		}
		note := storage.CounselNote{Session: doc.Counsel.SessionID, Now: now, Text: fmt.Sprintf("Sent to [Boss](goddard://task/%s): %s\n\n%s", target, title, instruction)}
		err = write(ctx, note, func(ctx context.Context, conn *sql.Conn) error {
			var exact bool
			if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM messages WHERE id=? AND session_id=? AND sent_by_task=? AND role='user' AND COALESCE(hidden,0)=0 AND content=?)`, item.ID, target, note.Session, expected).Scan(&exact); err != nil {
				return err
			}
			if !exact {
				return errors.New("Counsel delivery changed before confirmation")
			}
			_, err := lease.SaveSnapshotInTransaction(ctx, conn, &rev, result)
			return err
		})
		return result, err
	}
	return raw, nil
}
