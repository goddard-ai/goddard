//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BindBossDispatchRuntime connects an employee's scheduler lifecycle to the
// stable runtime submission path. resolve prepares or reuses the runtime
// while that lifecycle is locked and reports the observed chain workspace.
// Settlement uses the returned receipt and command identity for reconciliation.
func (b *StableRuntimeBackend) BindBossDispatchRuntime(
	session *boss.QueuedDispatchSession, task string, broker *resourcebroker.Broker,
	resolve func(context.Context, func(context.Context, *sql.Conn) error) (string, *boss.ChainWorkspaceEvidence, error),
) (*BossPromptAcceptance, error) {
	if session == nil || broker == nil || resolve == nil || session.Accept != nil || session.VerifyAcceptance != nil {
		return nil, errors.New("Boss runtime dispatch binding is unavailable")
	}
	var accepted BossPromptAcceptance
	var idleRuntime string
	session.Accept = func(ctx context.Context, prompt, supervisor string, identity storage.BossDispatchIdentity, authorize func(context.Context, *sql.Conn) error) (*boss.ChainWorkspaceEvidence, error) {
		runtime, evidence, err := resolve(ctx, authorize)
		if err != nil {
			accepted = BossPromptAcceptance{Task: task, Runtime: runtime}
			return nil, err
		}
		if err = b.anchorBossDispatchReservation(ctx, broker, task, runtime, identity.Reservation); err != nil {
			accepted = BossPromptAcceptance{Task: task, Runtime: runtime, Dispatch: identity}
			return nil, fmt.Errorf("anchor Boss dispatch reservation: %w", err)
		}
		// Re-admission after an idle model change can have no parked work.
		// Bind the reservation to the new runtime without submitting a turn.
		if session.Revival && prompt == "" {
			idleRuntime = runtime
			accepted = BossPromptAcceptance{Task: task, Runtime: runtime, Dispatch: identity}
			return evidence, nil
		}
		accepted, err = b.SubmitBossDispatchPrompt(ctx, task, runtime, prompt, supervisor, identity, authorize)
		if err != nil {
			return nil, fmt.Errorf("submit Boss prompt: %w", err)
		}
		return evidence, nil
	}
	session.VerifyAcceptance = func(ctx context.Context, conn *sql.Conn, _, employee json.RawMessage) error {
		if idleRuntime != "" {
			return verifyIdleAdmission(ctx, conn, task, idleRuntime, employee)
		}
		return accepted.VerifyInTransaction(ctx, conn)
	}
	return &accepted, nil
}

func verifyIdleAdmission(ctx context.Context, conn *sql.Conn, task, runtime string, employee json.RawMessage) error {
	prompt, _, err := boss.BuildQueuedLaunchPrompt(employee, true, nil)
	if err != nil {
		return err
	}
	if prompt != "" {
		return errors.New("idle employee gained a prompt during admission")
	}
	current, err := storage.LoadActiveDaemonRouteInTransaction(ctx, conn, task)
	if err != nil {
		return err
	}
	if runtime == "" || current != runtime {
		return errors.New("idle employee runtime changed during admission")
	}
	return nil
}

// BindSavedBossDispatchRuntime starts a runtime for an employee whose project
// has been persisted by the Boss lifecycle owner. It creates a fresh
// worktree when required by the ticket.
// Binary is a daemon-selected executable for the admitted provider. The
// scheduler holds adoptionSource’s lifecycle gate for an adoption.
func (b *StableRuntimeBackend) BindSavedBossDispatchRuntime(session *boss.QueuedDispatchSession, candidate boss.QueuedEmployeeCandidate, broker *resourcebroker.Broker, binary string, chain bool, adoptionSource string) (*BossPromptAcceptance, error) {
	if b.Sessions == nil || session == nil {
		return nil, errors.New("Boss task store is unavailable")
	}
	var employee struct {
		Ticket *struct {
			Provider, Model, Project, Workspace                     string
			ReasoningEffort, ServiceTier, ContextWindow, BaseBranch *string
			AdoptWorktree                                           string
		}
	}
	if err := json.Unmarshal(candidate.Record, &employee); err != nil {
		return nil, err
	}
	if employee.Ticket == nil {
		return nil, errors.New("Boss dispatch ticket is unavailable")
	}
	// Check the ticket before setting up worktree adoption. The persisted
	// session mode and workspace are checked again before provider launch.
	if err := boss.ValidateAssistantLaunch(candidate.Record, "ask", "local"); err != nil {
		return nil, err
	}
	ticket := employee.Ticket
	var adopt boss.PrepareDispatchAdoption
	if ticket.Workspace == "adopt" && !session.Revival {
		if adoptionSource == "" || session.Adopt != nil {
			return nil, errors.New("Boss worktree adoption source lifecycle is unavailable")
		}
		adopt = func(ctx context.Context, lease *boss.PromptAuthorityLease, authorize func(context.Context, *sql.Conn) error) (string, error) {
			return b.AdoptBossWorkspace(ctx, lease, adoptionSource, candidate.SessionID, ticket.Project, ticket.AdoptWorktree, authorize)
		}
	}
	acceptance, err := b.BindBossDispatchRuntime(session, candidate.SessionID, broker, func(ctx context.Context, authorize func(context.Context, *sql.Conn) error) (string, *boss.ChainWorkspaceEvidence, error) {
		snapshot, columns, err := b.Sessions.BeginSessionUpdate(ctx, candidate.SessionID)
		if err != nil {
			return "", nil, err
		}
		if !columns.BossManaged || columns.ArchivedAt != nil {
			return "", nil, errors.New("Boss task shell is unavailable")
		}
		projects, _ := b.Sessions.CatalogSnapshot()
		var projectPath string
		for _, project := range projects {
			if project.ID == columns.ProjectID && project.FriendPeerID == nil {
				projectPath = project.Path
				break
			}
		}
		guard := func(ctx context.Context, conn *sql.Conn) error {
			var current string
			if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, columns.ProjectID).Scan(&current); err != nil {
				return err
			}
			if current != projectPath {
				return errors.New("Boss project changed before runtime launch")
			}
			return authorize(ctx, conn)
		}
		workspace := snapshot["workspace"]
		var saved struct{ Kind string }
		if len(workspace) != 0 {
			if err := json.Unmarshal(workspace, &saved); err != nil {
				return "", nil, err
			}
		}
		var mode string
		if json.Unmarshal(snapshot["runtime_mode"], &mode) != nil {
			return "", nil, errors.New("Boss runtime permission mode is unavailable")
		}
		if err := boss.ValidateAssistantLaunch(candidate.Record, mode, saved.Kind); err != nil {
			return "", nil, err
		}
		if !session.Revival && ticket.Workspace == "worktree" && saved.Kind != "worktree" {
			project, err := savedRegisteredWorkspace(ctx, nil, projectPath, ticket.Project)
			if err != nil {
				return "", nil, err
			}
			name := fmt.Sprintf("boss-%s-%d", candidate.SessionID, candidate.Generation)
			created, err := createWorkspaceWorktree(ctx, project, &name, ticket.BaseBranch, false, nil)
			if err != nil {
				return "", nil, err
			}
			if err = b.Sessions.SaveBossDispatchWorktree(ctx, snapshot, columns, created.Path, created.Name, ticket.BaseBranch, guard); err != nil {
				return "", nil, fmt.Errorf("worktree %s requires reconciliation: %w", created.Path, err)
			}
			snapshot, _, err = b.Sessions.BeginSessionUpdate(ctx, candidate.SessionID)
			if err != nil {
				return "", nil, err
			}
			workspace = snapshot["workspace"]
		} else if !session.Revival && ticket.Workspace == "adopt" && saved.Kind != "worktree" {
			return "", nil, errors.New("Boss workspace adoption has not been persisted")
		}
		cwd, err := savedRegisteredWorkspace(ctx, workspace, projectPath, ticket.Project)
		if err != nil {
			return "", nil, err
		}
		runtime, err := runtimeUUID()
		if err != nil {
			return "", nil, err
		}
		opts := storage.StableAdmissionOptions{Provider: ticket.Provider, Model: &ticket.Model, ReasoningEffort: ticket.ReasoningEffort, ServiceTier: ticket.ServiceTier, ContextWindow: ticket.ContextWindow, Mode: mode, CWD: cwd, Binary: binary, BossAuthorize: guard}
		if err = b.StartBossRuntime(ctx, candidate.SessionID, runtime, opts); err != nil {
			return runtime, nil, fmt.Errorf("start Boss runtime: %w", err)
		}
		var evidence *boss.ChainWorkspaceEvidence
		if chain {
			revision, ok, err := repoGit(ctx, cwd, "rev-parse", "--verify", "HEAD")
			if err != nil {
				return runtime, nil, err
			}
			if !ok || revision == "" {
				return runtime, nil, errors.New("Boss chain workspace revision is unavailable")
			}
			evidence = &boss.ChainWorkspaceEvidence{Revision: revision, Workspace: cwd}
		}
		return runtime, evidence, nil
	})
	if err != nil {
		return nil, err
	}
	session.Adopt = adopt
	return acceptance, nil
}

// ResolveBossAdoptionOwner finds the current owner or the predecessor that
// already forwarded this checkout to the same recipient. The scheduler uses
// the result to acquire both lifecycle gates before it commits the handoff.
func (b *StableRuntimeBackend) ResolveBossAdoptionOwner(recipient, requested string) (string, error) {
	if b.Sessions == nil || !filepath.IsAbs(requested) {
		return "", errors.New("Boss worktree adoption is unavailable")
	}
	recipient, err := wireuuid.Normalize(recipient)
	if err != nil {
		return "", err
	}
	checkout, err := canonicalExisting(requested)
	if err != nil {
		return "", err
	}
	_, tasks := b.Sessions.CatalogSnapshot()
	var activeOwner, forwardedOwner string
	recipientBound := false
	for _, task := range tasks {
		var workspace struct {
			Kind, Path string
			AdoptedBy  *string
		}
		raw := task.Projection["workspace"]
		if len(raw) == 0 {
			continue
		}
		if err = json.Unmarshal(raw, &workspace); err != nil {
			return "", err
		}
		if workspace.Kind != "worktree" || canonicalBranchPath(workspace.Path) != checkout {
			continue
		}
		var id string
		if err = json.Unmarshal(task.Projection["id"], &id); err != nil {
			return "", err
		}
		if workspace.AdoptedBy != nil {
			if *workspace.AdoptedBy == recipient {
				if forwardedOwner != "" {
					return "", errors.New("Boss worktree has multiple forwarding owners")
				}
				forwardedOwner = id
			}
			continue
		}
		if id == recipient {
			recipientBound = true
			continue
		}
		if activeOwner != "" {
			return "", errors.New("Boss worktree has multiple current owners")
		}
		activeOwner = id
	}
	if activeOwner != "" {
		if recipientBound || forwardedOwner != "" {
			return "", errors.New("Boss worktree has conflicting adoption ownership")
		}
		return activeOwner, nil
	}
	if forwardedOwner != "" {
		return forwardedOwner, nil
	}
	return "", errors.New("Boss worktree has no eligible previous owner")
}

// AdoptBossWorkspace resolves an admitted checkout and commits the handoff.
// The caller retains the source and recipient lifecycle gates and verifies
// ticket, project and retry lineage in authorize. The returned name is used
// for the handoff notice on the recipient's initial prompt.
func (b *StableRuntimeBackend) AdoptBossWorkspace(
	ctx context.Context, lease *boss.PromptAuthorityLease, owner, recipient, project, requested string,
	authorize func(context.Context, *sql.Conn) error,
) (string, error) {
	if b.Sessions == nil || lease == nil || authorize == nil || !filepath.IsAbs(requested) {
		return "", errors.New("Boss worktree adoption is unavailable")
	}
	resolved, err := b.ResolveBossAdoptionOwner(recipient, requested)
	if err != nil {
		return "", err
	}
	if owner != resolved {
		return "", errors.New("Boss worktree owner changed before adoption")
	}
	from, columns, err := b.Sessions.BeginSessionUpdate(ctx, owner)
	if err != nil {
		return "", err
	}
	var workspace map[string]json.RawMessage
	if json.Unmarshal(from["workspace"], &workspace) != nil || workspace == nil {
		return "", errors.New("Boss adoption source workspace is unavailable")
	}
	// An older daemon may have persisted the forwarding edge before binding
	// the recipient. The storage transaction verifies that edge's recipient.
	delete(workspace, "adoptedBy")
	raw, err := json.Marshal(workspace)
	if err != nil {
		return "", err
	}
	cwd, err := savedRegisteredWorkspace(ctx, raw, project, project)
	if err != nil {
		return "", err
	}
	admitted, err := canonicalExisting(requested)
	if err != nil {
		return "", err
	}
	if cwd != admitted {
		return "", errors.New("Boss adoption source differs from the admitted checkout")
	}
	var name string
	err = b.Sessions.AdoptBossDispatchWorktree(ctx, owner, recipient, func(ctx context.Context, conn *sql.Conn) error {
		var currentProject string
		if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, columns.ProjectID).Scan(&currentProject); err != nil {
			return err
		}
		if !filepath.IsAbs(currentProject) || canonicalBranchPath(currentProject) != canonicalBranchPath(project) {
			return errors.New("Boss adoption source project changed")
		}
		expectation, err := lease.RepairAdoptionExpectationInTransaction(ctx, conn, recipient, owner)
		if err != nil {
			return err
		}
		if expectation != nil {
			if err = verifyBossRepairWorkspace(ctx, conn, expectation, recipient, admitted); err != nil {
				return err
			}
		}
		name, err = boss.ExpiredWorktreeOwnerInTransaction(ctx, conn, owner)
		if err != nil {
			return err
		}
		return authorize(ctx, conn)
	})
	if err != nil {
		return "", err
	}
	return name, nil
}

// The final edge contains recipient in this transaction because the session
// updates are staged in SQLite before the authorization callback runs.
func verifyBossRepairWorkspace(ctx context.Context, conn *sql.Conn, expected *boss.RepairAdoptionExpectation, recipient, checkout string) error {
	if canonicalBranchPath(expected.RootWorkspace) != checkout {
		return errors.New("repair worktree differs from the released chain attempt")
	}
	var projectPath string
	if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, expected.ProjectID).Scan(&projectPath); err != nil {
		return err
	}
	for _, repair := range expected.Repairs {
		if canonicalBranchPath(repair.Project) != canonicalBranchPath(projectPath) || canonicalBranchPath(repair.Worktree) != checkout {
			return errors.New("repair owner ticket names a different checkout")
		}
	}
	for i, owner := range expected.Owners {
		next := recipient
		if i+1 < len(expected.Owners) {
			next = expected.Owners[i+1]
		}
		var project string
		var raw sql.NullString
		if err := conn.QueryRowContext(ctx, `SELECT project_id,workspace FROM sessions WHERE id=?`, owner).Scan(&project, &raw); err != nil {
			return err
		}
		var workspace struct {
			Kind, Path, AdoptedBy string
			Borrowed              bool
		}
		if !raw.Valid || json.Unmarshal([]byte(raw.String), &workspace) != nil || project != expected.ProjectID ||
			workspace.Kind != "worktree" || workspace.Borrowed || canonicalBranchPath(workspace.Path) != checkout || workspace.AdoptedBy != next {
			return errors.New("repair worktree ownership lineage changed since retry")
		}
		link, err := storage.LoadStableLink(ctx, conn, owner)
		if err != nil {
			return err
		}
		if link != nil {
			return errors.New("repair worktree owner still has a runtime attachment")
		}
	}
	gitDir, ok, err := repoGit(ctx, checkout, "rev-parse", "--absolute-git-dir")
	if err != nil || !ok {
		return errors.Join(errors.New("repair worktree Git directory is unavailable"), err)
	}
	for _, name := range []string{"rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_START", "sequencer", "index.lock", "HEAD.lock"} {
		if _, err := os.Lstat(filepath.Join(gitDir, name)); !os.IsNotExist(err) {
			return errors.New("repair worktree has an in-progress Git operation")
		}
	}
	status, ok, err := repoGit(ctx, checkout, "status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none")
	if err != nil || !ok || status != "" {
		return errors.Join(errors.New("repair worktree changed after retry"), err)
	}
	revision, ok, err := repoGit(ctx, checkout, "rev-parse", "--verify", "HEAD")
	if err != nil || !ok || revision != expected.Revision {
		return errors.Join(errors.New("repair starting revision changed after retry"), err)
	}
	return nil
}

// PrepareSavedBossDispatch locks the employee and any adoption source before
// the scheduler obtains its Boss lease. Settle can inspect the receipt or
// command identity even when provider acceptance was uncertain.
func (b *StableRuntimeBackend) PrepareSavedBossDispatch(
	ctx context.Context, candidate boss.QueuedEmployeeCandidate, broker *resourcebroker.Broker, binary string, chain bool,
	validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
	settle func(context.Context, *boss.PromptAuthorityLease, boss.QueuedDispatchResult, BossPromptAcceptance, error) error,
) (*boss.QueuedDispatchSession, error) {
	if b.Sessions == nil || validate == nil || settle == nil {
		return nil, errors.New("Boss dispatch lifecycle is unavailable")
	}
	var employee struct {
		Ticket *struct{ Workspace, AdoptWorktree string }
	}
	if err := json.Unmarshal(candidate.Record, &employee); err != nil {
		return nil, err
	}
	if employee.Ticket == nil {
		return nil, errors.New("Boss dispatch ticket is unavailable")
	}
	isStarted := func() bool {
		_, tasks := b.Sessions.CatalogSnapshot()
		for _, task := range tasks {
			var id string
			if json.Unmarshal(task.Projection["id"], &id) == nil && id == candidate.SessionID {
				return task.Started
			}
		}
		return false
	}
	revival := isStarted()
	tasks := []string{candidate.SessionID}
	var adoptionSource string
	if !revival && employee.Ticket.Workspace == "adopt" {
		var err error
		adoptionSource, err = b.ResolveBossAdoptionOwner(candidate.SessionID, employee.Ticket.AdoptWorktree)
		if err != nil {
			return nil, err
		}
		tasks = append(tasks, adoptionSource)
	}
	release, err := b.LockBossTaskLifecycles(ctx, tasks...)
	if err != nil {
		return nil, err
	}
	if err := b.Sessions.PublishBossSession(ctx, candidate.SessionID); err != nil {
		release()
		return nil, err
	}
	if isStarted() != revival {
		release()
		return nil, errors.New("Boss employee launch lifecycle changed")
	}
	session := &boss.QueuedDispatchSession{Revival: revival, Validate: validate, Release: release}
	acceptance, err := b.BindSavedBossDispatchRuntime(session, candidate, broker, binary, chain, adoptionSource)
	if err != nil {
		release()
		return nil, err
	}
	session.Settle = func(ctx context.Context, lease *boss.PromptAuthorityLease, result boss.QueuedDispatchResult, dispatchErr error) error {
		return settle(ctx, lease, result, *acceptance, dispatchErr)
	}
	return session, nil
}

// AnchorBossResourceUpdate verifies the current provider under the caller's task lifecycle lock.
func (b *StableRuntimeBackend) AnchorBossResourceUpdate(ctx context.Context, broker *resourcebroker.Broker, task, reservation string) error {
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return errors.New("Boss runtime route is unavailable")
	}
	route.mu.Lock()
	runtime := route.runtime
	route.mu.Unlock()
	return b.anchorBossDispatchReservation(ctx, broker, task, runtime, reservation)
}

func (b *StableRuntimeBackend) anchorBossDispatchReservation(ctx context.Context, broker *resourcebroker.Broker, task, runtime, reservation string) error {
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil || b.Start == nil {
		return errors.New("Boss runtime route is unavailable")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	owner, ok := route.owner.(*storage.ManagedStableAttachment)
	if !current || !ok {
		return errors.New("Boss runtime reservation route changed")
	}
	return owner.AnchorBossDispatchReservation(ctx, broker, b.Start.Root, reservation)
}

// CheckBossAdoptionInTransaction validates the summoner's target before any
// new shell is committed. Dispatch repeats ownership and checkout checks under
// both lifecycle locks since the source can revive while this ticket waits.
func CheckBossAdoptionInTransaction(ctx context.Context, conn *sql.Conn, owner, projectID, project, requested string) error {
	if _, err := boss.ExpiredWorktreeOwnerInTransaction(ctx, conn, owner); err != nil {
		return err
	}
	var raw []byte
	if err := conn.QueryRowContext(ctx, `SELECT workspace FROM sessions WHERE id=? AND project_id=? AND boss_managed=1 AND json_extract(workspace,'$.kind')='worktree'`, owner, projectID).Scan(&raw); err != nil {
		return fmt.Errorf("Boss adoption requires a managed checkout in this project: %w", err)
	}
	checkout, err := savedRegisteredWorkspace(ctx, raw, project, project)
	if err != nil {
		return err
	}
	path, err := canonicalExisting(requested)
	if err != nil || checkout != path {
		return errors.New("Boss worktree changed before admission")
	}
	return nil
}
