//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type pinSource struct {
	SessionID      string `json:"sessionId"`
	MessageID      string `json:"messageId"`
	Quote          string `json:"quote"`
	QuoteTruncated bool   `json:"quoteTruncated"`
}
type pinTrigger struct {
	Type      string `json:"type"`
	OutcomeID string `json:"outcomeId"`
}
type pinResolution struct {
	At           uint64  `json:"at"`
	Evidence     string  `json:"evidence"`
	SupersededBy *string `json:"supersededBy"`
}
type instructionPin struct {
	ID          string         `json:"id"`
	Revision    uint64         `json:"revision"`
	Instruction string         `json:"instruction"`
	RetireWhen  string         `json:"retireWhen"`
	ProjectID   *string        `json:"projectId"`
	RetireOn    *pinTrigger    `json:"retireOn"`
	Source      *pinSource     `json:"source"`
	State       string         `json:"state"`
	CreatedAt   uint64         `json:"createdAt"`
	UpdatedAt   uint64         `json:"updatedAt"`
	Resolution  *pinResolution `json:"resolution"`
}

func clippedPinText(text string, limit int) (string, bool) {
	if utf8.RuneCountInString(text) <= limit {
		return text, false
	}
	return string([]rune(text)[:limit]) + " […]", true
}

func (p instructionPin) brief() instructionPin {
	if p.State == "candidate" {
		p.Instruction, _ = clippedPinText(p.Instruction, 250)
	}
	if p.Source != nil {
		s := *p.Source
		quote, truncated := clippedPinText(s.Quote, 300)
		s.Quote = quote
		s.QuoteTruncated = s.QuoteTruncated || truncated
		p.Source = &s
	}
	return p
}

func pinUUID(fields planFields, key string) (*string, error) {
	if !continuityPresent(fields[key]) {
		return nil, nil
	}
	id, err := continuityUUID(fields, key)
	return &id, err
}

func loadPinSource(ctx context.Context, conn *sql.Conn, state, action planFields, caller string) (*pinSource, error) {
	session, err := pinUUID(action, "sourceSessionId")
	if err != nil {
		return nil, err
	}
	message, err := pinUUID(action, "sourceMessageId")
	if err != nil {
		return nil, err
	}
	if session == nil && message == nil && caller == "" {
		return nil, nil
	}
	if session == nil || message == nil {
		return nil, errors.New("provide both source-session and source-message")
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return nil, err
	}
	project, err := continuityUUID(identity, "id")
	if err != nil {
		return nil, err
	}
	employee, err := lookupAssignmentEmployee(state, *session, true)
	if err != nil {
		return nil, err
	}
	if employee != nil {
		return nil, errors.New("source must be a Boss chat")
	}
	var content string
	err = conn.QueryRowContext(ctx, `SELECT m.content FROM messages m JOIN sessions s ON s.id=m.session_id
        WHERE s.id=? AND s.project_id=? AND s.boss_managed=1 AND s.planning IS NULL
        AND m.id=? AND m.role='user' AND COALESCE(m.hidden,0)=0 AND m.sent_by_task IS NULL
        AND m.notice IS NULL AND m.report_trigger IS NULL`, *session, project, *message).Scan(&content)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, errors.New("instruction pins must cite a visible human message in a Boss chat")
	}
	if err != nil {
		return nil, err
	}
	quote, short := clippedPinText(content, 8000)
	return &pinSource{*session, *message, quote, short}, nil
}

func validatePinInput(state, action planFields) (instructionPin, error) {
	var p instructionPin
	for key, dest := range map[string]*string{"instruction": &p.Instruction, "retireWhen": &p.RetireWhen} {
		text, err := continuityRequired[string](action, key)
		if err != nil || strings.TrimSpace(text) == "" {
			return p, fmt.Errorf("%s is required", key)
		}
		limit := 1000
		if key == "instruction" {
			limit = 2000
		}
		if utf8.RuneCountInString(text) > limit {
			return p, fmt.Errorf("%s exceeds %d characters", key, limit)
		}
		*dest = strings.TrimSpace(text)
	}
	var err error
	p.ProjectID, err = pinUUID(action, "projectId")
	if err != nil || !continuityPresent(action["retireOn"]) {
		return p, err
	}
	condition, err := continuityObject(action["retireOn"])
	if err != nil || len(condition) != 2 || string(condition["type"]) != `"outcomeCompleted"` {
		return p, errors.New("invalid instruction pin retirement condition")
	}
	id, err := continuityUUID(condition, "outcomeId")
	if err != nil {
		return p, err
	}
	var outcomes []struct{ ID string }
	if json.Unmarshal(state["outcomes"], &outcomes) == nil {
		for _, row := range outcomes {
			if row.ID == id {
				p.RetireOn = &pinTrigger{"outcomeCompleted", id}
				return p, nil
			}
		}
	}
	return p, errors.New("linked outcome does not exist")
}

func samePinValue[T comparable](a, b *T) bool { return a == b || a != nil && b != nil && *a == *b }

func applyPin(pins []instructionPin, kind string, action planFields, input instructionPin, now uint64) ([]instructionPin, string, error) {
	if kind == "pin" {
		candidate := -1
		for i, p := range pins {
			if p.Source == nil || input.Source == nil || p.Source.MessageID != input.Source.MessageID || p.Source.SessionID != input.Source.SessionID {
				continue
			}
			if p.State == "candidate" {
				if candidate < 0 {
					candidate = i
				}
				continue
			}
			if p.Instruction != input.Instruction {
				continue
			}
			if p.State != "active" || p.RetireWhen != input.RetireWhen || !samePinValue(p.ProjectID, input.ProjectID) || !samePinValue(p.RetireOn, input.RetireOn) {
				return nil, "", errors.New("this message already has a pin; edit its current revision or choose another source")
			}
			return pins, p.ID, nil
		}
		input.State = "active"
		input.UpdatedAt = now
		if candidate >= 0 {
			old := pins[candidate]
			if old.Revision == math.MaxUint64 {
				return nil, "", errors.New("invalid instruction pin revision")
			}
			input.ID, input.Revision, input.CreatedAt, input.Source = old.ID, old.Revision+1, old.CreatedAt, old.Source
			pins[candidate] = input
			return pins, input.ID, nil
		}
		id, err := wireuuid.New()
		if err != nil {
			return nil, "", err
		}
		input.ID, input.Revision, input.CreatedAt = id, 1, now
		return append(pins, input), id, nil
	}
	id, err := continuityUUID(action, "id")
	if err != nil {
		return nil, "", err
	}
	expected, err := continuityRequired[uint64](action, "expectedRevision")
	if err != nil {
		return nil, "", err
	}
	for i := range pins {
		p := &pins[i]
		if p.ID != id {
			continue
		}
		if kind == "retire" {
			evidence, err := continuityRequired[string](action, "evidence")
			if err != nil || strings.TrimSpace(evidence) == "" || utf8.RuneCountInString(evidence) > 1000 {
				return nil, "", errors.New("retirement evidence requires 1–1000 characters")
			}
			evidence = strings.TrimSpace(evidence)
			replacement, err := pinUUID(action, "supersededBy")
			if err != nil {
				return nil, "", err
			}
			if replacement != nil {
				found := false
				for _, other := range pins {
					if other.ID == *replacement && other.ID != id && other.State == "active" {
						found = true
						break
					}
				}
				if !found {
					return nil, "", errors.New("replacement must name another active instruction pin")
				}
			}
			if p.Resolution != nil && p.Resolution.Evidence == evidence && samePinValue(p.Resolution.SupersededBy, replacement) {
				return pins, id, nil
			}
			input.Resolution = &pinResolution{now, evidence, replacement}
		}
		if p.Revision != expected || expected == math.MaxUint64 {
			return nil, "", errors.New("instruction pin changed; reload its current revision")
		}
		if p.State != "active" && p.State != "candidate" {
			return nil, "", errors.New("instruction pin is already retired")
		}
		if kind == "retire" {
			p.Resolution = input.Resolution
			p.State = "retired"
			if p.Resolution.SupersededBy != nil {
				p.State = "superseded"
			}
		} else {
			p.Instruction, p.RetireWhen, p.RetireOn, p.ProjectID = input.Instruction, input.RetireWhen, input.RetireOn, input.ProjectID
			p.State = "active"
		}
		p.UpdatedAt, p.Revision = now, expected+1
		return pins, id, nil
	}
	return nil, "", errors.New("instruction pin does not exist")
}

func pinAction(raw json.RawMessage) (planFields, string, error) {
	fields, err := continuityObject(raw)
	if err != nil {
		return nil, "", err
	}
	kind, err := continuityRequired[string](fields, "type")
	if err != nil {
		return nil, "", err
	}
	keys, ok := map[string][]string{
		"list":   {"includeRetired"},
		"show":   {"id"},
		"pin":    {"instruction", "retireWhen", "projectId", "retireOn", "sourceSessionId", "sourceMessageId"},
		"edit":   {"id", "expectedRevision", "instruction", "retireWhen", "projectId", "retireOn"},
		"retire": {"id", "expectedRevision", "evidence", "supersededBy"},
	}[kind]
	if !ok {
		return nil, "", errors.New("unknown instruction pin operation")
	}
	for key := range fields {
		if key != "type" && !slices.Contains(keys, key) {
			return nil, "", errors.New("unknown instruction pin field")
		}
	}
	return fields, kind, nil
}

func pinResults(pins []instructionPin, kind, id string, includeRetired bool) ([]instructionPin, error) {
	result := []instructionPin{}
	size := 0
	for _, p := range pins {
		if p.State == "active" {
			scope := "all projects"
			if p.ProjectID != nil {
				scope = "project " + *p.ProjectID
				size += 83
			}
			size += utf8.RuneCountInString(fmt.Sprintf("- %s (revision %d, %s): %s\n  Retire when: %s\n", p.ID, p.Revision, scope, p.Instruction, p.RetireWhen))
		}
		if kind == "list" {
			if includeRetired || p.State == "active" || p.State == "candidate" {
				result = append(result, p.brief())
			}
		} else if id == p.ID {
			if kind != "show" {
				p = p.brief()
			}
			result = append(result, p)
		}
	}
	if kind != "list" && len(result) != 1 {
		return nil, errors.New("instruction pin does not exist")
	}
	if kind != "list" && kind != "show" && size > 8000 {
		return nil, errors.New("active instructions exceed the context budget; shorten or retire an existing pin first")
	}
	return result, nil
}

// InstructionPins keeps citation checks, revision guards, outcome resolution
// and the response on one roster snapshot.
func (g *PromptAuthorityGate) InstructionPins(ctx context.Context, db *sql.DB, caller string, rawAction json.RawMessage, fresh func() (json.RawMessage, error)) (any, error) {
	action, kind, err := pinAction(rawAction)
	if err != nil {
		return nil, err
	}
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
	var result []instructionPin
	read := kind == "list" || kind == "show"
	run := func() error {
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		expected := &revision
		if len(raw) == 0 && caller == "" && fresh != nil {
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
		if caller != "" {
			active, err := continuityUUID(state, "sessionId")
			if err != nil || active != caller {
				return errors.New("only the Boss chat or a human can manage instruction pins")
			}
			if err = lease.EnsureCoordinatorInTransaction(ctx, conn, caller); err != nil {
				return err
			}
		}
		var pins []instructionPin
		if value := state["instructionPins"]; value != nil {
			if err = json.Unmarshal(value, &pins); err != nil {
				return err
			}
		}
		if read {
			var id string
			if kind == "show" {
				id, err = continuityUUID(action, "id")
				if err != nil {
					return err
				}
			}
			include, err := bossBoolDefault(action, "includeRetired")
			if err != nil {
				return err
			}
			result, err = pinResults(pins, kind, id, include)
			return err
		}
		var input instructionPin
		if kind != "retire" {
			input, err = validatePinInput(state, action)
			if err != nil {
				return err
			}
			if input.ProjectID != nil {
				var exists bool
				if err = conn.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)", *input.ProjectID).Scan(&exists); err != nil {
					return err
				}
				if !exists {
					return errors.New("instruction scope must name a registered project")
				}
			}
		}
		if kind == "pin" {
			input.Source, err = loadPinSource(ctx, conn, state, action, caller)
			if err != nil {
				return err
			}
		}
		now := uint64(time.Now().Unix())
		pins, id, err := applyPin(pins, kind, action, input, now)
		if err != nil {
			return err
		}
		state["instructionPins"], err = json.Marshal(pins)
		if err != nil {
			return err
		}
		if err = reconcileInstructionPins(state, now); err != nil {
			return err
		}
		if err = json.Unmarshal(state["instructionPins"], &pins); err != nil {
			return err
		}
		result, err = pinResults(pins, kind, id, false)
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
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, expected, next)
		return err
	}
	if !read {
		err = queueAttemptTransaction(ctx, conn, run)
	} else if _, err = conn.ExecContext(ctx, "BEGIN"); err == nil {
		defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		err = run()
	}
	if err != nil {
		return nil, err
	}
	return map[string]any{"type": "instructionPins", "pins": result}, nil
}
