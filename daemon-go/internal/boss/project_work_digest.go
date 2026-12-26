package boss

import (
	"cmp"
	"encoding/json"
	"fmt"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ProjectWorkDigest renders the project inventory and recent top-level tasks
// in the Boss work digest, bounded independently of catalog size.
func ProjectWorkDigest(raw json.RawMessage, projects []storage.Project, sessions []storage.SessionListEntry, now uint64, automationCount int) (string, error) {
	var roster struct {
		SessionID string
		Identity  struct{ ID string }
		Employees []struct {
			SessionID string
			Identity  struct{ Name string }
		}
	}
	if len(raw) != 0 {
		if err := json.Unmarshal(raw, &roster); err != nil {
			return "", err
		}
	}
	names := make(map[string]string, len(roster.Employees))
	for _, employee := range roster.Employees {
		names[employee.SessionID] = employee.Identity.Name
	}
	type task struct {
		ID, ProjectID, Title, AutoTitle, Status, Provider string
		UpdatedAt                                         uint64
		LandedAt                                          *uint64
	}
	tasks := make(map[string][]task)
	for _, session := range sessions {
		row := session.Projection
		if !session.Started || continuityPresent(row["archived_at"]) || continuityPresent(row["side_chat_of"]) {
			continue
		}
		var item task
		for key, target := range map[string]*string{"id": &item.ID, "project_id": &item.ProjectID, "title": &item.Title, "auto_title": &item.AutoTitle, "status": &item.Status, "provider": &item.Provider} {
			_ = json.Unmarshal(row[key], target)
		}
		if item.ID == roster.SessionID {
			continue
		}
		_ = json.Unmarshal(row["updated_at"], &item.UpdatedAt)
		_ = json.Unmarshal(row["landed_at"], &item.LandedAt)
		tasks[item.ProjectID] = append(tasks[item.ProjectID], item)
	}
	for _, entries := range tasks {
		slices.SortStableFunc(entries, func(a, b task) int { return cmp.Compare(b.UpdatedAt, a.UpdatedAt) })
	}
	projects = slices.Clone(projects)
	latest := func(project storage.Project) uint64 {
		if entries := tasks[project.ID]; len(entries) != 0 {
			return entries[0].UpdatedAt
		}
		return project.CreatedAt
	}
	slices.SortStableFunc(projects, func(a, b storage.Project) int { return cmp.Compare(latest(b), latest(a)) })
	var digest strings.Builder
	omitted := 0
	for _, project := range projects {
		if project.ID == roster.Identity.ID {
			continue
		}
		var section strings.Builder
		fmt.Fprintf(&section, "## %s — %s · id %s", project.Name, project.Path, project.ID)
		if project.Starred {
			section.WriteString(" (starred)")
		}
		if project.Kind != nil && *project.Kind == "friends" {
			section.WriteString(" (friend chats)")
		}
		section.WriteByte('\n')
		entries := tasks[project.ID]
		for _, item := range entries[:min(len(entries), 10)] {
			title := item.Title
			if title == "New task" || strings.TrimSpace(title) == "" {
				title = item.AutoTitle
				if strings.TrimSpace(title) == "" {
					title = "New task"
				}
			}
			fmt.Fprintf(&section, "  - \"%s\" — %s · %s", clipWorkText(title, 80), workStatusLabel(item.Status), item.Provider)
			if name := names[item.ID]; name != "" {
				fmt.Fprintf(&section, " · employee %s", name)
			}
			if item.LandedAt != nil {
				section.WriteString(" · landed")
			}
			fmt.Fprintf(&section, " · %s\n", workDigestAge(now, item.UpdatedAt))
		}
		if len(entries) > 10 {
			fmt.Fprintf(&section, "  - …%d more tasks\n", len(entries)-10)
		}
		if digest.Len()+section.Len() > 12000 {
			omitted++
			continue
		}
		digest.WriteString(section.String())
	}
	if omitted > 0 {
		fmt.Fprintf(&digest, "## …%d more projects omitted — `goddard-agent boss projects list` returns the complete registered catalog\n", omitted)
	}
	brief, err := RosterWorkBrief(raw, sessions, now)
	if err != nil {
		return "", err
	}
	if automationCount > 0 {
		brief += fmt.Sprintf("## Automations\n%d configured — use `goddard-agent boss automation list` for schedules and details.\n", automationCount)
	}
	return boundWorkDigest(brief+digest.String(), 12000), nil
}

func workDigestAge(now, updated uint64) string {
	seconds := now - min(now, updated)
	switch {
	case seconds < 90:
		return "just now"
	case seconds < 3600:
		return fmt.Sprintf("%dm ago", seconds/60)
	case seconds < 86400:
		return fmt.Sprintf("%dh ago", seconds/3600)
	default:
		return fmt.Sprintf("%dd ago", seconds/86400)
	}
}

func workStatusLabel(status string) string {
	switch status {
	case "waiting":
		return "waiting for input"
	case "background":
		return "working in background"
	default:
		return status
	}
}
