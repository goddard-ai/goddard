//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func candidateHint(prompt string) bool {
	var lines []string
	fenced := false
	for _, line := range strings.Split(prompt, "\n") {
		start := strings.TrimSpace(line)
		if strings.HasPrefix(start, "```") || strings.HasPrefix(start, "~~~") {
			fenced = !fenced
			continue
		}
		if !fenced && !strings.HasPrefix(start, ">") {
			lines = append(lines, line)
		}
	}
	text := strings.ToLower(strings.Join(lines, "\n"))
	contains := func(words ...string) bool {
		for _, word := range words {
			if strings.Contains(text, word) {
				return true
			}
		}
		return false
	}
	return contains("until ", "before ", "while ", "from now on", "always ", "never ") &&
		contains("do not ", "don't ", "must ", "only ", "wait ", "hold ", "keep ", "always ", "never ")
}

func canCaptureInstruction(raw json.RawMessage, task, msg string) (bool, error) {
	var state struct {
		SessionID       string
		InstructionPins []instructionPin
	}
	if err := json.Unmarshal(raw, &state); err != nil {
		return false, err
	}
	if state.SessionID != task {
		return false, nil
	}
	candidates := 0
	for _, pin := range state.InstructionPins {
		if pin.Source != nil && pin.Source.SessionID == task && pin.Source.MessageID == msg {
			return false, nil
		}
		if pin.State == "candidate" {
			candidates++
		}
	}
	return candidates < 32, nil
}

// CaptureInstructionCandidate only proposes a review item. The caller must
// have committed a visible Boss prompt. Never hold the roster lease during
// evaluation, and recheck the source in case the chat was cleared meanwhile.
func (g *PromptAuthorityGate) CaptureInstructionCandidate(ctx context.Context, db *sql.DB, task, msg, text string, classify func(context.Context, string) bool) error {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	if ok, err := canCaptureInstruction(raw, task, msg); err != nil || !ok {
		return err
	}
	if !candidateHint(text) {
		prompt, _ := clippedPinText(text, 4000)
		if classify == nil || !classify(ctx, prompt) {
			return nil
		}
	}
	var lease *PromptAuthorityLease
	for {
		lease, err = g.TryObserve()
		if !errors.Is(err, ErrPromptAuthorityBusy) {
			break
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(25 * time.Millisecond):
		}
	}
	if err != nil {
		return err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	return queueAttemptTransaction(ctx, conn, func() error {
		current, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		if ok, err := canCaptureInstruction(current, task, msg); err != nil || !ok {
			return err
		}
		if err = lease.EnsureCoordinatorInTransaction(ctx, conn, task); err != nil {
			return err
		}
		state, err := continuityObject(current)
		if err != nil {
			return err
		}
		action := planFields{}
		action["sourceSessionId"], _ = json.Marshal(task)
		action["sourceMessageId"], _ = json.Marshal(msg)
		source, err := loadPinSource(ctx, conn, state, action, task)
		if err != nil {
			return err
		}
		quote, _ := clippedPinText(text, 8000)
		if source.Quote != quote {
			return nil
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		instruction, _ := clippedPinText(source.Quote, 2000)
		pin, err := json.Marshal(instructionPin{ID: id, Revision: 1, State: "candidate", Instruction: instruction, Source: source, CreatedAt: now, UpdatedAt: now})
		if err != nil {
			return err
		}
		pins, err := continuityArray(state, "instructionPins")
		if err != nil {
			return err
		}
		state["instructionPins"], err = json.Marshal(append(pins, pin))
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
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next)
		return err
	})
}
