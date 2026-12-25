package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ReadBossCatalog projects the stored Boss snapshot for catalog and session
// queries. Boss mutations belong to the daemon that owns the data directory.
func ReadBossCatalog(ctx context.Context, db *sql.DB) (BossCatalogView, error) {
	raw, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return BossCatalogView{}, err
	}
	return decodeBossCatalog(raw)
}

func decodeBossCatalog(raw json.RawMessage) (BossCatalogView, error) {
	type managedSession struct{ SessionID string }
	var snapshot struct {
		Identity  struct{ ID string }
		SessionID *string
		Employees []struct {
			SessionID string
			State     string
			Expired   bool
			Ticket    *SelectionTicket
		}
		RetiredEmployees []managedSession
		Planning         []managedSession
	}
	if err := json.Unmarshal(raw, &snapshot); err != nil {
		return BossCatalogView{}, err
	}
	project, err := wireuuid.Normalize(snapshot.Identity.ID)
	if err != nil {
		return BossCatalogView{}, err
	}
	view := BossCatalogView{ProjectID: project, ManagedIDs: make(map[string]bool), Employees: make(map[string]EmployeeSelection)}
	add := func(rawID string) (string, error) {
		id, err := wireuuid.Normalize(rawID)
		if err == nil {
			view.ManagedIDs[id] = true
		}
		return id, err
	}
	if snapshot.SessionID != nil {
		if _, err = add(*snapshot.SessionID); err != nil {
			return BossCatalogView{}, err
		}
	}
	for _, group := range [][]managedSession{snapshot.RetiredEmployees, snapshot.Planning} {
		for _, session := range group {
			if _, err = add(session.SessionID); err != nil {
				return BossCatalogView{}, err
			}
		}
	}
	for _, employee := range snapshot.Employees {
		id, err := add(employee.SessionID)
		if err != nil {
			return BossCatalogView{}, err
		}
		state := employee.State
		switch state {
		case "":
			state = "working"
		case "queued", "dispatching", "working", "finishing", "expired":
		default:
			return BossCatalogView{}, errors.New("invalid Boss employee lifecycle")
		}
		if employee.Expired {
			state = "expired"
		}
		view.Employees[id] = EmployeeSelection{Lifecycle: state, Ticket: employee.Ticket}
	}
	return view, nil
}
