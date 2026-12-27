package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type SearchAuthority struct {
	AllProjects bool
	Counsel     bool
}

type TranscriptEmployee struct {
	Name, JobTitle, Supervisor string
	Retired, Expired, Granted  bool
}

// TranscriptRoster keeps the current reporting tree separate from retained
// identities. Retired employees remain searchable but confer no authority.
type TranscriptRoster struct {
	Session, Counsel, Project, Name string
	Planning                        map[string]bool
	Employees                       map[string]TranscriptEmployee
}

func ReadTranscriptRoster(ctx context.Context, db *sql.DB) (TranscriptRoster, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return TranscriptRoster{}, err
	}
	var doc struct {
		SessionID                   string
		Identity                    struct{ ID, Name string }
		Counsel                     struct{ SessionID string }
		Planning                    []struct{ SessionID string }
		Employees, RetiredEmployees []json.RawMessage
	}
	if json.Unmarshal(raw, &doc) != nil || doc.Employees == nil {
		return TranscriptRoster{}, errors.New("invalid Boss transcript roster")
	}
	r := TranscriptRoster{Name: doc.Identity.Name, Planning: map[string]bool{}, Employees: map[string]TranscriptEmployee{}}
	for _, id := range []*string{&doc.SessionID, &doc.Identity.ID, &doc.Counsel.SessionID} {
		if *id != "" {
			*id, err = wireuuid.Normalize(*id)
			if err != nil {
				return TranscriptRoster{}, err
			}
		}
	}
	r.Session, r.Project, r.Counsel = doc.SessionID, doc.Identity.ID, doc.Counsel.SessionID
	for _, plan := range doc.Planning {
		id, err := wireuuid.Normalize(plan.SessionID)
		if err != nil {
			return TranscriptRoster{}, err
		}
		r.Planning[id] = true
	}
	for i, records := range [][]json.RawMessage{doc.RetiredEmployees, doc.Employees} {
		for _, raw := range records {
			record, err := continuityObject(raw)
			if err != nil {
				return TranscriptRoster{}, err
			}
			id, err := continuityUUID(record, "sessionId")
			if err != nil {
				return TranscriptRoster{}, err
			}
			var item struct {
				SupervisorID, JobTitle string
				Identity               struct{ Name string }
			}
			if json.Unmarshal(raw, &item) != nil {
				return TranscriptRoster{}, errors.New("invalid employee identity")
			}
			if item.SupervisorID != "" {
				item.SupervisorID, err = wireuuid.Normalize(item.SupervisorID)
				if err != nil {
					return TranscriptRoster{}, err
				}
			}
			expired, err := bossEmployeeExpired(record)
			if err != nil {
				return TranscriptRoster{}, err
			}
			grant, err := bossBoolDefault(record, "bossAuthority")
			if err != nil {
				return TranscriptRoster{}, err
			}
			r.Employees[id] = TranscriptEmployee{Name: item.Identity.Name, JobTitle: item.JobTitle, Supervisor: item.SupervisorID, Retired: i == 0, Expired: expired, Granted: grant}
		}
	}
	return r, nil
}

func (r TranscriptRoster) Employee(id string) bool {
	emp, ok := r.Employees[id]
	return ok && !emp.Retired
}

func (r TranscriptRoster) Managed(id string) bool {
	return id != "" && (id == r.Session || id == r.Counsel || r.Planning[id] || r.Employee(id))
}

func (r TranscriptRoster) Authority(id string) SearchAuthority {
	if id == "" {
		return SearchAuthority{}
	}
	emp := r.Employees[id]
	return SearchAuthority{AllProjects: id == r.Session || id == r.Counsel || r.Planning[id] || (r.Employee(id) && emp.Granted && !emp.Expired), Counsel: id == r.Counsel}
}

func ReadSearchAuthority(ctx context.Context, db *sql.DB, caller string) (SearchAuthority, error) {
	r, err := ReadTranscriptRoster(ctx, db)
	return r.Authority(caller), err
}

func (r TranscriptRoster) CanRead(caller, target string) bool {
	if caller == "" || caller == target || r.Authority(caller).AllProjects {
		return true
	}
	for range len(r.Employees) {
		if !r.Employee(target) {
			break
		}
		target = r.Employees[target].Supervisor
		if target == caller {
			return true
		}
	}
	return false
}

// Reports includes the employee, its side-chat parent and their transitive
// reports. Each reachable session is visited at most once even in a cycle.
func (r TranscriptRoster) Reports(caller, parent string) map[string]bool {
	children := map[string][]string{}
	for id, e := range r.Employees {
		if !e.Retired && e.Supervisor != "" {
			children[e.Supervisor] = append(children[e.Supervisor], id)
		}
	}
	seen := map[string]bool{}
	queue := []string{caller, parent}
	for len(queue) > 0 {
		id := queue[0]
		queue = queue[1:]
		if id == "" || seen[id] {
			continue
		}
		seen[id] = true
		queue = append(queue, children[id]...)
	}
	return seen
}
