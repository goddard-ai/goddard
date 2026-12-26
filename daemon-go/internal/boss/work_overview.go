package boss

import (
	"encoding/json"
	"fmt"
	"sort"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// WorkOverview renders the bounded project and fleet counts sent to Boss.
func WorkOverview(raw json.RawMessage, projects []storage.Project, sessions []storage.SessionListEntry, now uint64) (string, error) {
	var roster struct {
		SessionID string
		Identity  struct{ ID string }
		Employees []struct {
			SessionID, State string
			Blocker          json.RawMessage
		}
		Outcomes []struct {
			State    string
			Handoffs []struct{ Resolution json.RawMessage }
		}
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return "", err
	}
	type projectActivity struct {
		project                             storage.Project
		latest                              *uint64
		active, waiting, employees, blocked int
	}
	rows := make([]projectActivity, 0, len(projects))
	indices := make(map[string]int, len(projects))
	for _, project := range projects {
		if project.ID != roster.Identity.ID {
			indices[project.ID] = len(rows)
			rows = append(rows, projectActivity{project: project})
		}
	}
	sessionProjects := make(map[string]string, len(sessions))
	for _, session := range sessions {
		entry := session.Projection
		var id, project, status string
		_ = json.Unmarshal(entry["id"], &id)
		_ = json.Unmarshal(entry["project_id"], &project)
		sessionProjects[id] = project
		i, known := indices[project]
		if !known || id == roster.SessionID || !session.Started || continuityPresent(entry["archived_at"]) || continuityPresent(entry["side_chat_of"]) {
			continue
		}
		row := &rows[i]
		var updated uint64
		_ = json.Unmarshal(entry["updated_at"], &updated)
		if row.latest == nil || updated > *row.latest {
			row.latest = &updated
		}
		_ = json.Unmarshal(entry["status"], &status)
		switch status {
		case "connecting", "working", "background":
			row.active++
		case "waiting":
			row.waiting++
		}
	}
	var unmapped, open, pending int
	for _, employee := range roster.Employees {
		if employee.State == "expired" {
			continue
		}
		i, known := indices[sessionProjects[employee.SessionID]]
		if !known {
			unmapped++
			continue
		}
		rows[i].employees++
		if continuityPresent(employee.Blocker) {
			rows[i].blocked++
		}
	}
	for _, outcome := range roster.Outcomes {
		if outcome.State == "" || outcome.State == "open" {
			open++
		}
		for _, handoff := range outcome.Handoffs {
			if !continuityPresent(handoff.Resolution) {
				pending++
			}
		}
	}
	latest := func(row projectActivity) uint64 {
		if row.latest != nil {
			return *row.latest
		}
		return row.project.CreatedAt
	}
	sort.SliceStable(rows, func(i, j int) bool { return latest(rows[i]) > latest(rows[j]) })
	const heading = "Work overview — the `context` operation returns the full digest; `boss projects list` returns every registered project's canonical id, name, and path.\n"
	var body strings.Builder
	var folded int
	for _, row := range rows {
		tasks := row.active + row.waiting
		if tasks == 0 && row.employees == 0 {
			continue
		}
		line := row.project.Name + ": " + workCount(tasks, "task")
		var statuses []string
		if row.active > 0 {
			statuses = append(statuses, fmt.Sprintf("%d active", row.active))
		}
		if row.waiting > 0 {
			statuses = append(statuses, fmt.Sprintf("%d waiting", row.waiting))
		}
		if len(statuses) > 0 {
			line += " (" + strings.Join(statuses, ", ") + ")"
		}
		if row.employees > 0 {
			line += ", " + workCount(row.employees, "employee")
			if row.blocked > 0 {
				line += fmt.Sprintf(" (%d blocked)", row.blocked)
			}
		}
		if row.project.Starred {
			line += " · starred"
		}
		if row.project.Kind != nil && *row.project.Kind == "friends" {
			line += " · friend chats"
		}
		if len(heading)+body.Len()+len(line) > 1000 {
			folded++
			continue
		}
		body.WriteString(line + "\n")
	}
	if folded > 0 {
		fmt.Fprintf(&body, "…%d more projects\n", folded)
	}
	if unmapped > 0 {
		fmt.Fprintf(&body, "employees: %d live\n", unmapped)
	}
	if open > 0 {
		fmt.Fprintf(&body, "tasks: %d open (%s awaiting a decision)\n", open, workCount(pending, "handoff"))
	}
	brief, err := RosterWorkBrief(raw, sessions, now)
	if err != nil {
		return "", err
	}
	header := ""
	if body.Len() != 0 {
		header = heading + body.String()
	}
	if header == "" && brief == "" {
		return "", nil
	}
	return "<goddard-boss-context>\n" + header + boundWorkDigest(brief, 6000) + "\n</goddard-boss-context>\n\n", nil
}

func workCount(count int, unit string) string {
	if count != 1 {
		unit += "s"
	}
	return fmt.Sprintf("%d %s", count, unit)
}
