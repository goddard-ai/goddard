package boss

import (
	"cmp"
	"encoding/json"
	"fmt"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// RosterWorkBrief renders durable decisions first and current employees next.
func RosterWorkBrief(raw json.RawMessage, sessions []storage.SessionListEntry, now uint64) (string, error) {
	type employee struct {
		SessionID, JobTitle, State string
		Identity                   struct{ Name string }
		Blocker                    json.RawMessage
	}
	type outcome struct {
		ID, Outcome, State, SuccessCriteria string
		CreatedAt                           uint64
		Waiting                             *struct {
			Type, Note string
			At         uint64
		}
		CompletionConflict *struct{ Reason string }
		Handoffs           []struct {
			ID, Assignment, Intent string
			Resolution             json.RawMessage
		}
	}
	var roster struct {
		Employees, RetiredEmployees []employee
		Outcomes                    []outcome
	}
	if len(raw) == 0 {
		return "", nil
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return "", err
	}
	labels := make(map[string]string, len(roster.Employees)+len(roster.RetiredEmployees))
	for _, entries := range [][]employee{roster.Employees, roster.RetiredEmployees} {
		for _, row := range entries {
			labels[row.SessionID] = fmt.Sprintf("%s (%s)", row.Identity.Name, clipWorkText(row.JobTitle, 80))
		}
	}
	type decision struct {
		outcome
		attention bool
	}
	pending := make(map[string]bool)
	var decisions []decision
	for _, row := range roster.Outcomes {
		attention := row.CompletionConflict != nil
		for _, handoff := range row.Handoffs {
			if !continuityPresent(handoff.Resolution) {
				attention = true
				pending[handoff.Assignment] = true
			}
		}
		if attention || row.State == "open" || row.State == "" {
			decisions = append(decisions, decision{outcome: row, attention: attention})
		}
	}
	slices.SortStableFunc(decisions, func(a, b decision) int {
		if a.attention != b.attention {
			if a.attention {
				return -1
			}
			return 1
		}
		return cmp.Compare(b.CreatedAt, a.CreatedAt)
	})
	var body strings.Builder
	if len(decisions) > 0 {
		body.WriteString("## Tasks\n")
	}
	for _, row := range decisions {
		status := row.State
		if status == "" || status == "open" {
			switch {
			case row.attention:
				status = "needs attention"
			case row.Waiting != nil && (row.Waiting.Type == "dependency" || (row.Waiting.Type == "until" && row.Waiting.At > now)):
				status = "waiting"
			default:
				status = "open"
			}
		}
		fmt.Fprintf(&body, "  - \"%s\" — %s · %s\n", clipWorkText(row.Outcome, 80), status, row.ID)
		if row.attention && strings.TrimSpace(row.SuccessCriteria) != "" {
			fmt.Fprintf(&body, "    done when: %s\n", clipWorkText(strings.ReplaceAll(row.SuccessCriteria, "\n", " "), 200))
		}
		if row.attention && row.Waiting != nil {
			reason := clipWorkText(row.Waiting.Note, 200)
			if row.Waiting.Type == "until" {
				reason = fmt.Sprintf("until %d", row.Waiting.At)
			}
			fmt.Fprintf(&body, "    waiting: %s\n", reason)
		}
		for _, handoff := range row.Handoffs {
			if continuityPresent(handoff.Resolution) {
				continue
			}
			label := labels[handoff.Assignment]
			if label == "" {
				label = handoff.Assignment
			}
			fmt.Fprintf(&body, "    handoff %s pending — %s · intent: %s\n", handoff.ID, label, clipWorkText(handoff.Intent, 80))
		}
		if row.CompletionConflict != nil {
			fmt.Fprintf(&body, "    closure conflict — %s\n", clipWorkText(row.CompletionConflict.Reason, 80))
		}
	}
	visible := slices.DeleteFunc(roster.Employees, func(row employee) bool {
		return row.State == "expired" && !continuityPresent(row.Blocker) && !pending[row.SessionID]
	})
	score := func(row employee) int {
		n := 0
		if !continuityPresent(row.Blocker) {
			n += 2
		}
		if row.State == "expired" {
			n++
		}
		return n
	}
	slices.SortStableFunc(visible, func(a, b employee) int { return cmp.Compare(score(a), score(b)) })
	if len(visible) > 0 {
		body.WriteString("## Employees\n")
	}
	statuses := make(map[string]string, len(sessions))
	for _, session := range sessions {
		var id, status string
		_ = json.Unmarshal(session.Projection["id"], &id)
		_ = json.Unmarshal(session.Projection["status"], &status)
		statuses[id] = status
	}
	for _, row := range visible[:min(8, len(visible))] {
		status := statuses[row.SessionID]
		if status == "" {
			status = "idle"
		}
		fmt.Fprintf(&body, "  - %s — %s", labels[row.SessionID], workStatusLabel(status))
		if row.State == "expired" {
			body.WriteString(" — finished")
		}
		if continuityPresent(row.Blocker) {
			body.WriteString(" · blocker flagged")
		}
		body.WriteByte('\n')
	}
	if len(visible) > 8 {
		fmt.Fprintf(&body, "  - …%d more employees — use `goddard-agent boss roster`\n", len(visible)-8)
	}
	return body.String(), nil
}

func clipWorkText(text string, cap int) string {
	runes := []rune(text)
	if len(runes) > cap {
		return string(runes[:cap]) + " […]"
	}
	return text
}

func boundWorkDigest(digest string, cap int) string {
	const tail = "\n…Work brief shortened. Use `goddard-agent boss context` or `boss roster` and targeted transcript reads for details; `goddard-agent boss projects list` returns the complete registered project catalog.\n"
	if len([]rune(digest)) > cap {
		digest = clipWorkText(digest, cap-len([]rune(tail)))
		if end := strings.LastIndexByte(digest, '\n'); end >= 0 {
			digest = digest[:end]
		}
		digest += tail
	}
	return digest
}
