package boss

import (
	"cmp"
	"encoding/json"
	"fmt"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func rosterDuration(s uint64) string {
	switch {
	case s < 60:
		return fmt.Sprintf("%ds", s)
	case s < 3600:
		return fmt.Sprintf("%dm", s/60)
	case s < 86400:
		return fmt.Sprintf("%dh", s/3600)
	default:
		return fmt.Sprintf("%dd", s/86400)
	}
}

// EmployeeRoster mirrors the compact, ordered employee and wave digest.
func EmployeeRoster(raw json.RawMessage, projects []storage.Project, sessions []storage.SessionListEntry, now uint64) (string, error) {
	var doc struct {
		Employees []struct {
			SessionID, JobTitle, State string
			Identity                   struct{ Name string }
			Blocker                    json.RawMessage
			Expired                    bool
			ExpiredAt                  *uint64
			Expiry                     *struct{ Cause string }
		}
		Waves []struct {
			ID         string
			ResolvedAt *uint64
			Members    []struct{ Outcome json.RawMessage }
		}
	}
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &doc); err != nil {
			return "", err
		}
	}
	names := make(map[string]string, len(projects))
	for _, project := range projects {
		names[project.ID] = project.Name
	}
	tasks := make(map[string]storage.SessionListEntry, len(sessions))
	for _, s := range sessions {
		var id string
		if err := json.Unmarshal(s.Projection["id"], &id); err != nil {
			return "", err
		}
		tasks[id] = s
	}
	type row struct {
		rank       int
		name, line string
	}
	rows := make([]row, 0, len(doc.Employees))
	counts := map[string]int{}
	live, queued := 0, 0
	for _, e := range doc.Employees {
		task := tasks[e.SessionID]
		provider, model, updated := "unknown", "auto", now
		var project, state string
		var ws struct {
			Kind               string
			Branch, BaseBranch *string
		}
		for key, target := range map[string]any{"project_id": &project, "provider": &provider, "model": &model, "status": &state, "updated_at": &updated, "workspace": &ws} {
			if value := task.Projection[key]; continuityPresent(value) {
				if err := json.Unmarshal(value, target); err != nil {
					return "", err
				}
			}
		}
		location, ok := names[project]
		if !ok {
			location = "unknown project"
		}
		if ws.Kind == "worktree" && ws.Branch != nil {
			location += "/" + *ws.Branch
		} else if (ws.Kind == "worktree" || ws.Kind == "newWorktree") && ws.BaseBranch != nil {
			location += "/" + *ws.BaseBranch
		}
		expired := e.State == "expired" || e.Expired
		blocked := continuityPresent(e.Blocker)
		status := "idle"
		switch {
		case expired:
			status = "expired"
		case blocked || state == "failed":
			status = "blocked"
		case state == "working" || state == "connecting":
			status = "working"
		case state == "waiting" || state == "background":
			status = "finishing"
		}
		if !expired {
			live++
			counts[status]++
			if task.HasQueuedMessages {
				queued++
			}
		}
		rank := 2
		switch {
		case status == "working":
			rank = 0
		case task.HasQueuedMessages:
			rank = 1
		case expired:
			rank = 3
		}
		flags := ""
		switch {
		case blocked && task.HasQueuedMessages:
			flags = " [blocker, queued]"
		case blocked:
			flags = " [blocker]"
		case task.HasQueuedMessages:
			flags = " [queued]"
		}
		if e.ExpiredAt != nil {
			updated = *e.ExpiredAt
		}
		if e.Expiry != nil {
			cause := e.Expiry.Cause
			switch cause {
			case "exitedMidTurn":
				cause = "exited-mid-turn"
			case "exitedIdle":
				cause = "exited-idle"
			case "parkedWork":
				cause = "parked-work"
			case "unansweredAsk":
				cause = "unanswered-ask"
			}
			status += " (" + cause + ")"
		}
		line := fmt.Sprintf("%s (%s) — %s/%s, %s %s, %s%s", e.Identity.Name, e.JobTitle, provider, model, status, rosterDuration(now-min(now, updated)), location, flags)
		rows = append(rows, row{rank, strings.ToLower(e.Identity.Name), line})
	}
	slices.SortStableFunc(rows, func(a, b row) int { return cmp.Or(cmp.Compare(a.rank, b.rank), cmp.Compare(a.name, b.name)) })
	var out strings.Builder
	fmt.Fprintf(&out, "%d live: %d working, %d idle, %d finishing, %d blocked, %d queued", live, counts["working"], counts["idle"], counts["finishing"], counts["blocked"], queued)
	for _, r := range rows {
		out.WriteByte('\n')
		out.WriteString(r.line)
	}
	for _, w := range doc.Waves {
		done := 0
		for _, m := range w.Members {
			if continuityPresent(m.Outcome) {
				done++
			}
		}
		state := "in flight"
		if w.ResolvedAt != nil {
			state = "resolved"
		}
		fmt.Fprintf(&out, "\nwave \"%s\" %s — %d/%d members done", w.ID, state, done, len(w.Members))
	}
	return out.String(), nil
}
