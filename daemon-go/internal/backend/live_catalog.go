package backend

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// BossCatalogView is a detached Boss snapshot. ManagedIDs includes the Boss
// chat, active and retired employees, and planning sessions; Employees holds
// active employees only, as required by the selection projection.
type BossCatalogView struct {
	ProjectID  string
	ManagedIDs map[string]bool
	Employees  map[string]EmployeeSelection
}

// LiveCatalogSource combines a Boss snapshot with the current live project and
// session list. The Boss service remains responsible for producing its view.
type LiveCatalogSource struct {
	Sessions        *storage.LiveSessions
	Boss            func(context.Context) (BossCatalogView, error)
	DefaultCWD      string
	ProjectlessRoot *string
}

func (s *LiveCatalogSource) Snapshot(ctx context.Context) (CatalogSnapshot, error) {
	if s.Sessions == nil || s.Boss == nil {
		return CatalogSnapshot{}, errors.New("live catalog source is not initialized")
	}
	boss, err := s.Boss(ctx)
	if err != nil {
		return CatalogSnapshot{}, err
	}
	projects, sessions := s.Sessions.CatalogSnapshot()
	return CatalogSnapshot{Projects: projects, Sessions: sessions, BossProjectID: boss.ProjectID, ManagedIDs: boss.ManagedIDs, Employees: boss.Employees, DefaultCWD: s.DefaultCWD, ProjectlessRoot: s.ProjectlessRoot}, nil
}
