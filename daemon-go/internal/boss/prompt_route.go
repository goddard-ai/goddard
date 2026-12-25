package boss

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrEmployeePrompt identifies Rust's unconditional employee prompt refusal,
// which also applies to retired employees and precedes target resolution.
var ErrEmployeePrompt = errors.New("employees cannot prompt another task")

// ErrFencedBossPrompt identifies a credential belonging to a retired or
// unpublished Boss generation.
var ErrFencedBossPrompt = errors.New("Boss prompt sender is fenced")

type PromptRouteKind string

const (
	PromptRouteOrdinary PromptRouteKind = "ordinary"
	PromptRouteCounsel  PromptRouteKind = "counsel"
	PromptRouteControl  PromptRouteKind = "control"
)

// PromptRoute classifies the Boss-dependent branch, but does not authorize
// delivery. Counsel needs its human-turn and target checks; control requires
// employee authority and lifecycle checks; Boss principals also need the
// coordinator availability check. All paths need their settings, session,
// runtime, and delivery checks before committing an admission.
type PromptRoute struct {
	Kind            PromptRouteKind
	Target          string
	Sender          PromptRole
	AddressedTarget PromptRole
	ResolvedTarget  PromptRole
}

// ResolvePromptRouteInTransaction classifies a direct-task prompt against one
// SQLite write transaction and a rotation journal loaded under the Boss
// operation gate. The caller must hold both gates through its admission. A
// changed target cannot be delivered using ownership of the original task.
func ResolvePromptRouteInTransaction(ctx context.Context, conn *sql.Conn, journal *PromptRotationJournal, source, target string) (PromptRoute, error) {
	var result PromptRoute
	var err error
	if source, err = wireuuid.Normalize(source); err != nil {
		return result, err
	}
	if target, err = wireuuid.Normalize(target); err != nil {
		return result, err
	}
	result.Sender, result.AddressedTarget, err = ReadPromptRolesInTransaction(ctx, conn, source, target)
	if err != nil {
		return PromptRoute{}, err
	}
	fenced, err := promptBossChatFenced(ctx, conn, journal, source, result.Sender)
	if err != nil {
		return PromptRoute{}, err
	}
	if fenced {
		return PromptRoute{}, ErrFencedBossPrompt
	}
	if result.Sender.EmployeeIncludingRetired() {
		return PromptRoute{}, ErrEmployeePrompt
	}
	result.Target, err = ResolvePromptTargetInTransaction(ctx, conn, journal, target)
	if err != nil {
		return PromptRoute{}, err
	}
	_, result.ResolvedTarget, err = ReadPromptRolesInTransaction(ctx, conn, source, result.Target)
	if err != nil {
		return PromptRoute{}, err
	}
	switch {
	case result.Sender.Counsel:
		result.Kind = PromptRouteCounsel
	case result.ResolvedTarget.Managed() || (result.Sender.Managed() && !result.Sender.BossPrincipal()):
		result.Kind = PromptRouteControl
	default:
		result.Kind = PromptRouteOrdinary
	}
	return result, nil
}
