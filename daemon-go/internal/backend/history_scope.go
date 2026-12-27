package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
)

type historyScope struct {
	roster                  boss.TranscriptRoster
	sessions                map[string]map[string]json.RawMessage
	projects                map[string]string
	kinds                   map[string]string
	allowed                 map[string]bool
	excluded, personMatches int
	description             string
}

func (s historyScope) classify(id string, row map[string]json.RawMessage, project string, managed bool) string {
	if s.roster.Planning[id] || (len(row["planning"]) != 0 && string(row["planning"]) != "null") {
		return "plan"
	}
	if _, ok := s.roster.Employees[id]; ok {
		return "employee"
	}
	if s.roster.Session == id || (managed && project == s.roster.Project) {
		return "boss"
	}
	if managed {
		return "employee"
	}
	return "task"
}

func (s historyScope) personIDs(person string) (map[string]bool, int, error) {
	needle := strings.ToLower(strings.TrimSpace(person))
	if needle == "" {
		return nil, 0, errors.New("--person must not be empty")
	}
	ids := map[string]bool{}
	for id, e := range s.roster.Employees {
		if asciiSearchLower(e.Name) == needle {
			ids[id] = true
		}
	}
	if len(ids) == 0 {
		for id, e := range s.roster.Employees {
			if strings.Contains(strings.ToLower(e.Name), needle) {
				ids[id] = true
			}
		}
	}
	count := len(ids)
	if needle == "boss" || strings.Contains(strings.ToLower(s.roster.Name), needle) {
		count++
		for id, kind := range s.kinds {
			if kind == "boss" || kind == "plan" {
				ids[id] = true
			}
		}
	}
	if len(ids) == 0 {
		return nil, 0, fmt.Errorf("person `%s` matches no employee or Boss identity", person)
	}
	return ids, count, nil
}

func (b *AgentHistoryBackend) historyScope(ctx context.Context, caller string, scoped, bossOperation bool, project, person, filterKind *string) (historyScope, error) {
	var s historyScope
	roster, err := boss.ReadTranscriptRoster(ctx, b.DB)
	if err != nil {
		return s, err
	}
	authority := roster.Authority(caller)
	global := authority.AllProjects || (bossOperation && caller == "")
	if bossOperation && !global {
		return s, errors.New("only the boss or a human can search history")
	}
	if !bossOperation && !(scoped && authority.Counsel) && (b.ToolsEnabled == nil || !b.ToolsEnabled()) {
		return s, errors.New("agent tools are disabled")
	}
	s = historyScope{roster: roster, sessions: map[string]map[string]json.RawMessage{}, projects: map[string]string{}, kinds: map[string]string{}, allowed: map[string]bool{}}
	projects, entries := b.Sessions.CatalogSnapshot()
	for _, p := range projects {
		s.projects[p.ID] = p.Name
	}
	for _, entry := range entries {
		row := entry.Projection
		var id, p string
		var managed bool
		if json.Unmarshal(row["id"], &id) != nil || json.Unmarshal(row["project_id"], &p) != nil {
			continue
		}
		_ = json.Unmarshal(row["boss_managed"], &managed)
		s.sessions[id] = row
		s.kinds[id] = s.classify(id, row, p, managed)
	}
	var own, parent string
	if !bossOperation {
		if json.Unmarshal(s.sessions[caller]["project_id"], &own) != nil {
			return s, fmt.Errorf("task %s is unknown to the daemon", caller)
		}
		_ = json.Unmarshal(s.sessions[caller]["side_chat_of"], &parent)
	}
	employee := roster.Employee(caller)
	selected := ""
	if project != nil {
		selected = searchProject(projects, *project)
		if !global && !employee && selected != own {
			return s, fmt.Errorf("project `%s` is not this task's project", *project)
		}
		if selected == "" {
			return s, fmt.Errorf("project `%s` is unknown to the daemon", *project)
		}
	}
	var people map[string]bool
	if person != nil {
		people, s.personMatches, err = s.personIDs(*person)
		if err != nil {
			return s, err
		}
	}
	var reports map[string]bool
	switch {
	case global:
		s.description = "every project on this daemon — task, employee, Boss-chat and planning records, including archived records"
	case employee:
		s.description = "your own record plus the employees you supervise, including archived records"
		reports = roster.Reports(caller, parent)
	default:
		selected = own
		s.description = fmt.Sprintf("project '%s' — its task transcripts, including archived records", s.projects[own])
	}
	for id, row := range s.sessions {
		var p string
		_ = json.Unmarshal(row["project_id"], &p)
		if (selected != "" && p != selected) || (filterKind != nil && *filterKind != s.kinds[id]) || (people != nil && !people[id]) {
			continue
		}
		if global || (employee && reports[id]) || (!employee && string(row["boss_managed"]) != "true") {
			s.allowed[id] = true
		} else {
			s.excluded++
		}
	}
	return s, nil
}

func (s historyScope) addIdentity(hit map[string]any, row historyMessage) {
	id := row.SessionID
	if employee, ok := s.roster.Employees[id]; ok {
		if employee.JobTitle != "" {
			hit["jobTitle"] = employee.JobTitle
		}
		hit["employeeExpired"] = employee.Expired
		if s.kinds[id] == "employee" {
			hit["person"] = employee.Name
		}
	}
	if s.kinds[id] == "boss" || s.kinds[id] == "plan" {
		hit["person"] = s.roster.Name
	}
	if row.SentByTask != nil {
		sender := *row.SentByTask
		if employee, ok := s.roster.Employees[sender]; ok {
			hit["recordedBy"] = employee.Name
		} else if sender == s.roster.Session {
			hit["recordedBy"] = s.roster.Name
		} else if state := s.sessions[sender]; state != nil {
			hit["recordedBy"] = historyTitle(state)
		}
	}
}
