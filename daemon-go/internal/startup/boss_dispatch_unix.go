//go:build darwin || linux

package startup

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BossDispatchConfig supplies the daemon's resource and provider authorities.
type BossDispatchConfig struct {
	ReadSettings           func() ([]byte, error)
	CoordinatorAgentHelper string
	Broker                 *resourcebroker.Broker
	ValidatePath           func(string) (string, error)
	ResolveBinary          func(context.Context, string) (string, error)
	Summon                 func(*boss.PromptAuthorityGate, func()) *backend.BossSummonBackend
}

// StartBossDispatch owns queue recovery and the associated request handlers.
func StartBossDispatch(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, cfg BossDispatchConfig, stderr io.Writer) (func(), error) {
	if runtime == nil || runtime.Start == nil || cfg.Broker == nil || cfg.ValidatePath == nil || cfg.ResolveBinary == nil || cfg.Summon == nil {
		return nil, errors.New("Boss dispatch configuration is incomplete")
	}
	helper := cfg.CoordinatorAgentHelper
	if helper != "" {
		info, err := os.Stat(helper)
		if err != nil {
			return nil, fmt.Errorf("Boss agent helper: %w", err)
		}
		if !filepath.IsAbs(helper) || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
			return nil, errors.New("Boss agent helper requires an absolute executable file")
		}
	}
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		return nil, err
	}
	lease, err := gate.TryObserve()
	if err != nil {
		return nil, err
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		lease.Close()
		return nil, err
	}
	err = lease.ImportLegacyRoster(ctx, conn, filepath.Join(owner.Root(), "boss"))
	err = errors.Join(err, conn.Close())
	if err == nil {
		boss.MigratePlanDocuments(owner.Root())
		var raw json.RawMessage
		raw, _, err = boss.ReadSnapshot(ctx, db)
		if err == nil {
			err = boss.EnsurePersonaFiles(owner.Root(), raw)
		}
		if err == nil {
			err = boss.RecoverDeliverables(owner.Root(), raw)
		}
	}
	lease.Close()
	if err != nil {
		return nil, fmt.Errorf("import Boss roster: %w", err)
	}
	counselEnabled := func() bool {
		if cfg.ReadSettings == nil {
			return false
		}
		settings, err := cfg.ReadSettings()
		flags := struct {
			Boss    bool `json:"boss_experiment_enabled"`
			Counsel bool `json:"counsel_experiment_enabled"`
		}{Boss: true}
		return err == nil && json.Unmarshal(settings, &flags) == nil && flags.Boss && flags.Counsel
	}
	runtime.Start.CounselQueue = func(ctx context.Context, conn *sql.Conn, task string, prompt storage.SubmittedPrompt) (bool, error) {
		if !counselEnabled() {
			return false, nil
		}
		if prompt.SentByTask != nil {
			lease, err := gate.TryObserve()
			if errors.Is(err, boss.ErrPromptAuthorityBusy) {
				return false, storage.ErrAgentQueueRetry
			}
			if err != nil {
				return false, err
			}
			defer lease.Close()
			if err = lease.EnsureCoordinatorInTransaction(ctx, conn, task); err != nil {
				return false, err
			}
		}
		return boss.AuthorizeCounselQueue(ctx, conn, task, prompt)
	}
	runtime.Start.CounselAccess = func(ctx context.Context, task string) (bool, error) {
		role, err := boss.ReadProjectSubmissionRole(ctx, db, task)
		if err != nil || !role.Counsel {
			return false, err
		}
		if role.BossPrincipal() || role.EmployeeIncludingRetired() || !counselEnabled() {
			return false, errors.New("Counsel is unavailable")
		}
		return true, nil
	}
	authorizeBossChat := func(ctx context.Context, task string) (func(context.Context, *sql.Conn) error, func(), error) {
		row, err := runtime.Sessions.Get(task)
		if err != nil {
			return nil, nil, err
		}
		if string(row["boss_managed"]) != "true" {
			return nil, nil, nil
		}
		lease, err := gate.TryObserve()
		if err != nil {
			return nil, nil, err
		}
		return func(ctx context.Context, conn *sql.Conn) error {
			if err := owner.ValidateBossConnection(ctx, conn); err != nil {
				return err
			}
			raw, _, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			var roster struct {
				boss.CoordinatorRoster
				Identity struct{ ID string }
			}
			if err := json.Unmarshal(raw, &roster); err != nil {
				return errors.New("desktop runtime access requires the active Boss chat")
			}
			var project string
			var planning sql.NullString
			if err := conn.QueryRowContext(ctx, `SELECT project_id, planning FROM sessions WHERE id=? AND boss_managed=1`, task).Scan(&project, &planning); err != nil {
				return err
			}
			if roster.Counsel.SessionID == task {
				role, _, err := boss.ReadPromptRolesInTransaction(ctx, conn, task, task)
				if err != nil {
					return err
				}
				if !role.Counsel || role.BossPrincipal() || role.EmployeeIncludingRetired() || planning.Valid || !counselEnabled() {
					return errors.New("Counsel is unavailable")
				}
			} else if err := lease.EnsureCoordinatorInTransaction(ctx, conn, task); err != nil {
				return err
			}
			if roster.SessionID != task && roster.Counsel.SessionID != task {
				var marker struct{ PlanFile string }
				if json.Unmarshal([]byte(planning.String), &marker) != nil || marker.PlanFile == "" || marker.PlanFile != roster.PlanFile(task) {
					return errors.New("desktop runtime access requires the active Boss chat or a registered planning session")
				}
			}
			if project != roster.Identity.ID {
				return errors.New("Boss chat project changed")
			}
			return nil
		}, lease.Close, nil
	}
	var blockers boss.PlanBlockers
	runtime.Start.EmployeePrompt = func(ctx context.Context, task, supervisor string, generation uint64, launch *boss.EmployeeLaunch) (string, func(context.Context, *sql.Conn) error, error) {
		raw, revision, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return "", nil, err
		}
		prefix, err := boss.EmployeePersonaPrefix(raw, task, supervisor, generation)
		if err != nil {
			return "", nil, err
		}
		row, err := runtime.Sessions.Get(task)
		if err != nil {
			return "", nil, err
		}
		var project, provider string
		if json.Unmarshal(row["project_id"], &project) != nil || json.Unmarshal(row["provider"], &provider) != nil {
			return "", nil, errors.New("employee project is unavailable")
		}
		instructions, delivery, err := boss.PrepareImplementation(owner.Root(), raw, task, project, provider, *launch)
		if err != nil {
			return "", nil, err
		}
		launch.ObservePlan = blockers.Observer(delivery)
		move, err := boss.WorkspaceLaunchContext(raw, task, launch)
		if err != nil {
			return "", nil, err
		}
		return instructions + prefix + move, func(ctx context.Context, conn *sql.Conn) error {
			_, current, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			if current != revision {
				return errors.New("Boss roster changed before employee prompt submission")
			}
			return delivery.CheckRoute(ctx, conn, launch.Runtime)
		}, nil
	}
	coordinatorContext := func(raw json.RawMessage, task string) (string, error) {
		var roster boss.CoordinatorRoster
		if err := json.Unmarshal(raw, &roster); err != nil {
			return "", err
		}
		if roster.Counsel.SessionID == task {
			if !counselEnabled() {
				return "", errors.New("Counsel is disabled by the experiment setting")
			}
			projects, sessions := runtime.Sessions.CatalogSnapshot()
			return boss.CounselContext(raw, task, projects, sessions)
		}
		prefix, err := boss.CoordinatorPersonaPrefix(raw, task, filepath.Join(owner.Root(), "boss", "files"))
		if err != nil {
			return "", err
		}
		if task != roster.SessionID {
			return prefix, nil
		}
		projects, sessions := runtime.Sessions.CatalogSnapshot()
		names := make(map[string]string, len(projects))
		for _, project := range projects {
			names[project.ID] = project.Name
		}
		pins, err := boss.InstructionPinContext(raw, names)
		if err != nil {
			return "", err
		}
		overview, err := boss.WorkOverview(raw, projects, sessions, uint64(time.Now().Unix()))
		if err != nil {
			return "", err
		}

		return overview + boss.DelegationContext + pins + prefix, nil
	}
	runtime.Start.BossQueueContext = func(ctx context.Context, task, runtimeID string) (string, func(context.Context, *sql.Conn) error, error) {
		raw, revision, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return "", nil, err
		}
		var roster boss.CoordinatorRoster
		if err = json.Unmarshal(raw, &roster); err != nil {
			return "", nil, err
		}
		var prefix string
		var delivery *boss.PlanDelivery
		if roster.Counsel.SessionID == task || roster.SessionID == task || roster.PlanFile(task) != "" {
			prefix, err = coordinatorContext(raw, task)
		} else {
			prefix, err = boss.QueuedEmployeePersonaPrefix(raw, task)
			if err == nil {
				var instructions string
				instructions, delivery, err = boss.ImplementationFollowup(owner.Root(), raw, task)
				prefix = instructions + prefix
			}
		}
		if err != nil {
			return "", nil, err
		}
		return prefix, func(ctx context.Context, conn *sql.Conn) error {
			_, current, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			if current != revision {
				return storage.ErrAgentQueueRetry
			}
			return delivery.CheckRoute(ctx, conn, runtimeID)
		}, nil
	}
	runtime.Start.AuthorizeBossPrompt = func(ctx context.Context, task string) (string, func(context.Context, *sql.Conn) error, func(), error) {
		validate, release, err := authorizeBossChat(ctx, task)
		if err != nil || validate == nil {
			return "", validate, release, err
		}
		raw, revision, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			release()
			return "", nil, nil, err
		}
		prefix, err := coordinatorContext(raw, task)
		if err != nil {
			release()
			return "", nil, nil, err
		}
		return prefix, func(ctx context.Context, conn *sql.Conn) error {
			if err := validate(ctx, conn); err != nil {
				return err
			}
			_, current, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			if current != revision {
				return errors.New("Boss roster changed before prompt submission")
			}
			return nil
		}, release, nil
	}
	runtime.Start.AuthorizeComposer = boss.AuthorizeLiveComposer
	runtime.Start.AuthorizeReport = gate.AuthorizeReport
	runtime.Start.AuthorizeBossChat = func(ctx context.Context, task, cwd string) (func(context.Context, *sql.Conn) error, func(), error) {
		validate, release, err := authorizeBossChat(ctx, task)
		if err != nil || validate == nil {
			return validate, release, err
		}
		if filepath.Clean(cwd) != filepath.Join(owner.Root(), "boss", "workspace") {
			release()
			return nil, nil, errors.New("Boss chat runtime must use its owned workspace")
		}
		return validate, release, nil
	}
	if helper != "" {
		runtime.Start.EmployeeAgent = func(ctx context.Context, task string) (*storage.StableAgentLaunch, func(context.Context) context.Context, error) {
			check, err := boss.EmployeeAgentAuthority(ctx, db, task)
			if err != nil || check == nil {
				return nil, nil, err
			}
			return &storage.StableAgentLaunch{
				HelperPath: helper, DescriptorDir: filepath.Join(owner.Root(), "boss", "agent-ingress", task),
				DeveloperInstructions:     "Use goddard-agent boss report-blocker --text only when supervisor action is required.",
				AllowExistingWithoutAgent: true,
			}, check, nil
		}
		runtime.Start.EmployeeComputer = func(ctx context.Context, task string) (*storage.StableAgentLaunch, func(context.Context) error, error) {
			raw, _, err := boss.ReadSnapshot(ctx, db)
			if err != nil || len(raw) == 0 {
				return nil, nil, err
			}
			check, err := boss.EmployeeComputerAuthority(db, raw, task)
			if err != nil || check == nil {
				return nil, nil, err
			}
			return &storage.StableAgentLaunch{
				HelperPath: helper, DescriptorDir: filepath.Join(owner.Root(), "boss", "agent-ingress", task),
				DeveloperInstructions:     "Use the scoped goddard-agent computer CLI for granted Computer Use tasks.",
				AllowExistingWithoutAgent: true,
			}, check, nil
		}
		runtime.Start.AgentLaunch = func(ctx context.Context, task string) (*storage.StableAgentLaunch, error) {
			raw, _, err := boss.ReadSnapshot(ctx, db)
			if err != nil {
				return nil, err
			}
			var roster boss.CoordinatorRoster
			if len(raw) == 0 {
				return nil, nil
			}
			if err := json.Unmarshal(raw, &roster); err != nil {
				return nil, err
			}
			if roster.Counsel.SessionID != task && roster.SessionID != task && roster.PlanFile(task) == "" {
				return nil, nil
			}
			row, err := runtime.Sessions.Get(task)
			if err != nil || string(row["provider"]) != `"codex"` {
				return nil, err
			}
			instructions := "Use the scoped goddard-agent CLI for Boss operations. Use goddard-agent boss --help to discover commands."
			if roster.Counsel.SessionID == task {
				instructions = "Use the scoped goddard-agent CLI to read task transcripts and search history as Counsel."
			}
			return &storage.StableAgentLaunch{
				HelperPath:            helper,
				DescriptorDir:         filepath.Join(owner.Root(), "boss", "agent-ingress", task),
				DeveloperInstructions: instructions,
			}, nil
		}
	}
	broker := cfg.Broker
	type ticketOptions struct {
		Provider, Model, Project                    string
		ReasoningEffort, ServiceTier, ContextWindow *string
	}
	checkTicket := func(raw json.RawMessage) (*ticketOptions, error) {
		var record struct{ Ticket *ticketOptions }
		if err := json.Unmarshal(raw, &record); err != nil {
			return nil, err
		}
		if record.Ticket == nil || !storage.StableProviderSupported(record.Ticket.Provider) {
			return nil, errors.New("Boss ticket provider is unavailable")
		}
		if _, err := cfg.ValidatePath(record.Ticket.Project); err != nil {
			return nil, err
		}
		return record.Ticket, nil
	}
	readState := func(ctx context.Context) (json.RawMessage, error) {
		raw, _, err := boss.ReadSnapshot(ctx, db)
		return raw, err
	}
	runtime.SidebarBoss = &backend.SidebarBoss{DB: db, Gate: gate}
	workerCtx, stop := context.WithCancel(ctx)
	var worker *boss.QueueWorker
	wake := func() { worker.Wake() }
	runtime.Start.CounselDelivered = wake
	// Dispatch may also have been explicitly enabled at startup without a
	// settings key. An explicit disable takes effect on subsequent requests.
	enabled := func(context.Context) bool {
		if cfg.ReadSettings == nil {
			return false
		}
		raw, err := cfg.ReadSettings()
		var settings map[string]json.RawMessage
		if err != nil || json.Unmarshal(raw, &settings) != nil || settings == nil {
			return false
		}
		flag, ok := settings["boss_experiment_enabled"]
		return !ok || string(flag) == "true"
	}
	summon := cfg.Summon(gate, wake)
	summon.Fallback = runtime.Fallback
	type stopRecord struct {
		Assignment struct{ OutcomeID string }
		SessionID  string
		State      string
		Cancelled  bool
		Expiry     struct{ Cause string }
		Ticket     struct{ Reservation, PendingReservation string }
	}
	readStopRecords := func(raw json.RawMessage) ([]stopRecord, error) {
		var roster struct{ Employees []stopRecord }
		err := json.Unmarshal(raw, &roster)
		return roster.Employees, err
	}
	pendingStop := func(record stopRecord) bool {
		return record.Cancelled && (record.State == "queued" || record.State == "finishing" && record.Expiry.Cause == "stopped")
	}
	stopEmployeeIf := func(ctx context.Context, caller, task string, matches func(stopRecord) bool) error {
		if caller != "" {
			return errors.New("Boss stop requires a human client")
		}
		release, err := runtime.LockBossTaskLifecycles(ctx, task)
		if err != nil {
			return err
		}
		defer release()
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		raw, err := readState(ctx)
		if err != nil {
			return err
		}
		records, err := readStopRecords(raw)
		if err != nil {
			return err
		}
		var selected *stopRecord
		for _, record := range records {
			if record.SessionID == task {
				if selected != nil {
					return errors.New("duplicate Boss employee")
				}
				selected = &record
			}
		}
		if matches != nil && (selected == nil || !matches(*selected)) {
			return nil
		}
		if selected == nil {
			return errors.New("Boss employee is unavailable")
		}
		validate := func(_ context.Context, _ *sql.Conn, _, employee json.RawMessage) error {
			_, err := checkTicket(employee)
			return err
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		if selected.State == "queued" || selected.State == "expired" {
			err = lease.StopQueuedEmployee(ctx, conn, broker, task, validate)
			return errors.Join(err, conn.Close())
		}
		employee, err := lease.BeginActiveEmployeeStop(ctx, conn, task, validate)
		if err = errors.Join(err, conn.Close()); err != nil {
			return err
		}
		var stopping stopRecord
		if err = json.Unmarshal(employee, &stopping); err != nil {
			return err
		}
		if err = runtime.StopBossProviderRuntime(ctx, task); err != nil {
			return err
		}
		for _, reservation := range []string{stopping.Ticket.Reservation, stopping.Ticket.PendingReservation} {
			if reservation != "" {
				if err = broker.CancelPrepared(task, reservation); err != nil {
					return err
				}
			}
		}
		conn, err = db.Conn(ctx)
		if err != nil {
			return err
		}
		err = lease.CompleteActiveEmployeeStop(ctx, conn, task, validate)
		return errors.Join(err, conn.Close())
	}
	stopEmployee := func(ctx context.Context, caller, task string) error { return stopEmployeeIf(ctx, caller, task, nil) }
	// Recheck the stop marker after acquiring both lifecycle and authority
	// locks. A stale reconciler snapshot must never stop a revived employee.
	settlePendingStops := func(ctx context.Context, raw json.RawMessage, outcome string) (bool, error) {
		records, err := readStopRecords(raw)
		if err != nil {
			return false, err
		}
		matches := func(record stopRecord) bool {
			return pendingStop(record) && (outcome == "" || record.Assignment.OutcomeID == outcome)
		}
		var stopErr error
		found := false
		for _, record := range records {
			if matches(record) {
				found = true
				stopErr = errors.Join(stopErr, stopEmployeeIf(ctx, "", record.SessionID, matches))
			}
		}
		return found, stopErr
	}
	runtime.StopRemovedEmployees = func(ctx context.Context, ids []string) {
		raw, err := readState(ctx)
		if err != nil || len(raw) == 0 {
			return
		}
		records, err := readStopRecords(raw)
		if err != nil {
			return
		}
		removed := make(map[string]bool, len(ids))
		for _, id := range ids {
			removed[id] = true
		}
		for _, r := range records {
			if r.State == "queued" && removed[r.SessionID] {
				if err := stopEmployeeIf(ctx, "", r.SessionID, func(current stopRecord) bool { return current.State == "queued" }); err != nil {
					fmt.Fprintf(stderr, "stop queued employee after project removal: %v\n", err)
				}
			}
		}
	}
	var scheduler backend.BossSchedulerConfig
	finishPermissions := func(ctx context.Context, task string) error {
		return gate.FinishPermissionChange(ctx, db, task, func() error { return runtime.StopBossProviderRuntime(ctx, task) }, func(id string) error { return broker.CancelPrepared(task, id) })
	}
	deliverEmployeeInput := func(ctx context.Context, task string, input boss.ControlPrompt, composer bool) error {
		lease, release, err := acquireEmployeeInput(ctx, runtime, gate, task)
		if err != nil {
			return err
		}
		defer release()
		defer lease.Close()
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		var queued bool
		var stale []string
		if composer {
			queued, stale, err = lease.QueueComposerPrompt(ctx, conn, task, input.ID, input.Prompt, input.Delivery)
		} else {
			stale, err = lease.QueueControlPrompt(ctx, conn, task, input)
			queued = err == nil
		}
		if errors.Is(err, boss.ErrComposerLive) && !runtime.HasEmployeeRoute(task) {
			if input.Delivery == "steer" {
				return errors.Join(backend.ErrNoEmployeeTurn, conn.Close())
			}
			stale, err = lease.QueueDetachedEmployee(ctx, conn, task, input, composer)
			queued = err == nil
		}
		closeErr := conn.Close()
		if errors.Is(err, boss.ErrComposerLive) && closeErr == nil {
			// The Boss principal interrupts through the queue. Delegated
			// supervisors and the human composer steer an active turn.
			var live storage.EmployeeInput
			if input.Sender != "" {
				live.Sender = &input.Sender
				role, err := boss.ReadProjectSubmissionRole(ctx, db, input.Sender)
				if err != nil {
					return err
				}
				if role.BossPrincipal() && input.Delivery != "steer" {
					live.InterruptID, err = resourcebroker.NewReservationID()
					if err != nil {
						return err
					}
				}
			}
			if input.Delivery == "steer" || input.Delivery == "interrupt" && live.InterruptID == "" {
				id, err := wireuuid.Normalize(input.ID)
				if err != nil {
					return err
				}
				err = runtime.SteerEmployeeComposer(ctx, task, id, input.Prompt, input.Sender, func(ctx context.Context, conn *sql.Conn, delivery storage.EmployeeSteerDelivery) error {
					return lease.RecordComposerSteer(ctx, conn, task, input, !composer, delivery)
				})
				if input.Delivery == "steer" || !errors.Is(err, backend.ErrNoEmployeeTurn) {
					return err
				}
			}
			return runtime.EnqueueEmployeeComposer(ctx, task, input.ID, input.Prompt, live, func(ctx context.Context, conn *sql.Conn) error {
				return lease.AcceptEmployeePrompt(ctx, conn, task, input)
			})
		}
		err = errors.Join(err, closeErr)
		if queued {
			for _, reservation := range stale {
				err = errors.Join(err, broker.CancelPrepared(task, reservation))
			}
			lease.Close()
			release()
			defer wake()
			if composer {
				return errors.Join(err, runtime.DispatchComposerEmployee(ctx, scheduler, task))
			}
		}
		return err
	}
	control := &backend.BossControlBackend{
		Resume: func(ctx context.Context, caller, task string, retryPlan bool) error {
			release, err := runtime.LockBossTaskLifecycles(ctx, task)
			if err != nil {
				return err
			}
			defer release()
			if caller == "" && !retryPlan {
				if err = runtime.MemoryRecovery.UserResume(task); err != nil {
					return err
				}
			}
			stale, err := gate.ResumeEmployee(ctx, db, caller, task, retryPlan)
			if err != nil {
				return err
			}
			defer wake()
			if retryPlan {
				err = finishPermissions(ctx, task)
			}
			for _, reservation := range stale {
				err = errors.Join(err, broker.CancelPrepared(task, reservation))
			}
			return err
		},
		SetModel: func(ctx context.Context, caller, task, provider, model string, effort *string) error {
			if err := runtime.SetBossModel(ctx, db, gate, broker, caller, task, provider, model, effort); err != nil {
				return err
			}
			wake()
			return nil
		},
		SetWorkspace: func(ctx context.Context, caller, task, workspace string, base *string) error {
			release, err := runtime.LockBossTaskLifecycles(ctx, task)
			if err != nil {
				return err
			}
			defer release()
			defer wake()
			return runtime.SetBossWorkspace(ctx, db, gate, broker, caller, task, workspace, base)
		},
		SetResources: func(ctx context.Context, caller, task string, raw json.RawMessage) error {
			release, err := runtime.LockBossTaskLifecycles(ctx, task)
			if err != nil {
				return err
			}
			defer release()
			defer wake()
			return gate.SetEmployeeResources(ctx, db, caller, task, raw, broker)
		},
		SetPermissions: func(ctx context.Context, caller, task string, changes json.RawMessage) error {
			release, err := runtime.LockBossTaskLifecycles(ctx, task)
			if err != nil {
				return err
			}
			defer release()
			if err = gate.SetEmployeePermissions(ctx, db, caller, task, changes, &blockers); err != nil {
				return err
			}
			defer wake()
			return finishPermissions(ctx, task)
		},
		SetPersona: func(ctx context.Context, caller, task string, persona *string) error {
			err := gate.SetEmployeePersona(ctx, db, caller, task, persona)
			if err == nil {
				wake()
			}
			return err
		},
		SetPlan: func(ctx context.Context, caller, task string, action map[string]json.RawMessage) error {
			release, err := runtime.LockBossTaskLifecycles(ctx, task)
			if err != nil {
				return err
			}
			defer release()
			retire, err := gate.SetEmployeePlan(ctx, db, caller, task, action, &blockers)
			if err != nil {
				return err
			}
			defer wake()
			if retire {
				return runtime.StopBossProviderRuntime(ctx, task)
			}
			return nil
		},
		SetPurpose: func(ctx context.Context, caller, task, purpose string) error {
			return gate.SetEmployeePurpose(ctx, db, caller, task, purpose)
		},
		Composer: func(ctx context.Context, task, submission, prompt, delivery string) error {
			return deliverEmployeeInput(ctx, task, boss.ControlPrompt{ID: submission, Prompt: prompt, Delivery: delivery}, true)
		},
		Prompt: func(ctx context.Context, task string, input boss.ControlPrompt) error {
			id, err := resourcebroker.NewReservationID()
			if err != nil {
				return err
			}
			input.ID = id
			return deliverEmployeeInput(ctx, task, input, false)
		},
		Enabled:  func(context.Context) bool { return true },
		Fallback: summon,
		Stop: func(ctx context.Context, caller, task string) error {
			if err := stopEmployee(ctx, caller, task); err != nil {
				return err
			}
			wake()
			return nil
		},
		StartNow: func(ctx context.Context, caller, task string) (backend.BossSummonResult, error) {
			return BossStartNow(ctx, db, runtime, gate, wake, caller, task)
		},
	}
	withBossState := func(ctx context.Context, caller, denied string, use func(json.RawMessage) error) error {
		if caller == "" {
			raw, err := readState(ctx)
			if err != nil {
				return err
			}
			return use(raw)
		}
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
			return err
		}
		defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		if denied != "" {
			if err = lease.EnsureBossAuthorityInTransaction(ctx, conn, caller, denied); err != nil {
				return err
			}
			raw, _, err := boss.ReadSnapshotInTransaction(ctx, conn)
			if err != nil {
				return err
			}
			return use(raw)
		}
		if err = lease.EnsureCoordinatorInTransaction(ctx, conn, caller); err != nil {
			return err
		}
		raw, _, err := boss.ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		var roster struct{ SessionID string }
		if err = json.Unmarshal(raw, &roster); err != nil || roster.SessionID != caller {
			return errors.New("only the active Boss chat can read daemon-wide Boss context")
		}
		return use(raw)
	}
	withCoordinatorState := func(ctx context.Context, caller string, use func(json.RawMessage) error) error {
		return withBossState(ctx, caller, "", use)
	}
	readCoordinatorState := func(ctx context.Context, caller string) (json.RawMessage, error) {
		var state json.RawMessage
		err := withCoordinatorState(ctx, caller, func(raw json.RawMessage) error {
			state = raw
			return nil
		})
		return state, err
	}
	readAdvisoryState := func(ctx context.Context, caller, denied string) (json.RawMessage, error) {
		if backend.IsCounselIngress(ctx, caller) {
			raw, err := readState(ctx)
			if err != nil {
				return nil, err
			}
			if _, err = boss.CounselState(raw, caller); err != nil {
				return nil, err
			}
			return raw, nil
		}
		var state json.RawMessage
		err := withBossState(ctx, caller, denied, func(raw json.RawMessage) error { state = raw; return nil })
		return state, err
	}
	automations := backend.AutomationReads{Path: filepath.Join(owner.Root(), "automations.json")}
	openBoss := func(ctx context.Context, provider string, model *string, mode string) (any, any, error) {
		raw, err := readState(ctx)
		if err != nil {
			return nil, nil, err
		}
		var roster struct {
			SessionID string
			Identity  struct{ ID string }
		}
		if len(raw) == 0 {
			return createBossChat(ctx, db, owner, runtime, gate, provider, model, mode, "")
		}
		if json.Unmarshal(raw, &roster) != nil {
			return nil, nil, errors.New("Boss chat has not been initialized")
		}
		if roster.SessionID == "" {
			return createBossChat(ctx, db, owner, runtime, gate, provider, model, mode, "")
		}
		projects, sessions := runtime.Sessions.CatalogSnapshot()
		for _, entry := range sessions {
			var id, projectID string
			if err := json.Unmarshal(entry.Projection["id"], &id); err != nil {
				return nil, nil, err
			}
			if id != roster.SessionID {
				continue
			}
			var workspace struct{ Kind string }
			if raw := entry.Projection["workspace"]; len(raw) != 0 {
				if err := json.Unmarshal(raw, &workspace); err != nil {
					return nil, nil, err
				}
			}
			if err := json.Unmarshal(entry.Projection["project_id"], &projectID); err != nil {
				return nil, nil, err
			}
			archived := entry.Projection["archived_at"]
			if projectID != roster.Identity.ID || (workspace.Kind != "" && workspace.Kind != "local") ||
				(len(archived) != 0 && string(archived) != "null") {
				return repairBossChat(ctx, db, owner, runtime, gate, id, roster.Identity.ID)
			}
			for _, project := range projects {
				if project.ID == projectID {
					return entry.Projection, project, nil
				}
			}
			return repairBossChat(ctx, db, owner, runtime, gate, id, roster.Identity.ID)
		}
		return createBossChat(ctx, db, owner, runtime, gate, provider, model, mode, roster.SessionID)
	}
	runtime.Fallback = &backend.BossViewBackend{
		CounselRecommendation: func(ctx context.Context, caller string, action map[string]json.RawMessage) (json.RawMessage, error) {
			if string(action["type"]) == `"send"` {
				result, err := gate.SendCounsel(ctx, db, caller, action, runtime.DeliverCounselInstruction)
				if err != nil {
					return nil, err
				}
				wake()
				return result, nil
			}
			if string(action["type"]) == `"decide"` {
				result, err := gate.DecideCounsel(ctx, db, caller, action, func(task string) error {
					row, err := runtime.Sessions.Hydrate(ctx, task)
					if err != nil {
						return err
					}
					var provider, mode string
					var model *string
					if json.Unmarshal(row["provider"], &provider) != nil || json.Unmarshal(row["runtime_mode"], &mode) != nil || len(row["model"]) > 0 && json.Unmarshal(row["model"], &model) != nil {
						return errors.New("Counsel chat is unavailable")
					}
					_, _, err = openBoss(ctx, provider, model, mode)
					return err
				}, runtime.CommitCounselNote)
				if err == nil {
					wake()
				}
				return result, err
			}
			return gate.CounselRecommendation(ctx, db, caller, action, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
		},
		InstructionPins: func(ctx context.Context, caller string, action json.RawMessage) (any, error) {
			return gate.InstructionPins(ctx, db, caller, action, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
		},
		PersonaDefaults: func(ctx context.Context, caller string) (any, error) {
			var result any
			err := withBossState(ctx, caller, "only the boss or a human can inspect persona defaults", func(raw json.RawMessage) error {
				var err error
				if len(raw) == 0 && caller == "" {
					// First activation must issue stable persona IDs for later edits.
					lease, err := gate.TryObserve()
					if err != nil {
						return err
					}
					defer lease.Close()
					raw, _, err = boss.ReadSnapshot(ctx, db)
					if err != nil {
						return err
					}
					if len(raw) == 0 {
						raw, err = freshBossRosterForOwner(owner)
						if err != nil {
							return err
						}
						if _, err = boss.SaveSnapshot(ctx, db, nil, raw); err != nil {
							return err
						}
					}
				}
				result, err = boss.InspectPersonaDefaults(raw)
				return err
			})
			return result, err
		},
		ReportBlocker: func(ctx context.Context, caller, message string) error {
			err := gate.ReportBlocker(ctx, db, caller, message, runtime.Sessions, runtime.DeliverBossReport)
			if err == nil {
				wake()
			}
			return err
		},
		EditRoster: func(ctx context.Context, caller string, op map[string]json.RawMessage) (json.RawMessage, error) {
			state, err := gate.EditRoster(ctx, db, caller, op, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
			if err != nil {
				return nil, err
			}
			defer wake()
			if string(op["type"]) == `"setOutcomeState"` || string(op["type"]) == `"resolveHandoff"` {
				var outcome string
				if err = json.Unmarshal(op["outcome"], &outcome); err != nil {
					return nil, err
				}
				outcome, err = wireuuid.Normalize(outcome)
				if err != nil {
					return nil, err
				}
				changed, err := settlePendingStops(ctx, state, outcome)
				if err != nil {
					return nil, err
				}
				if changed {
					err = withBossState(ctx, caller, "Boss planning authority changed", func(raw json.RawMessage) error { state = raw; return nil })
					if err != nil {
						return nil, err
					}
				}
			}
			return state, err
		},
		Deliverable: func(ctx context.Context, caller string, op boss.DeliverableOperation) (any, error) {
			workspace := func() (string, error) {
				_, dir, err := runtime.EmployeeCheckout(ctx, caller)
				return dir, err
			}
			return gate.Deliverable(ctx, db, caller, op, workspace, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
		},
		FileOperation: func(ctx context.Context, caller, kind, name, content string) (any, error) {
			return gate.FileOperation(ctx, db, caller, kind, name, content, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
		},
		SetResourcePolicy: func(ctx context.Context, caller string, raw json.RawMessage) (json.RawMessage, error) {
			policy, err := gate.SetResourcePolicy(ctx, db, broker, caller, raw, func() (json.RawMessage, error) { return freshBossRosterForOwner(owner) })
			if err == nil {
				wake()
			}
			return policy, err
		},
		HandoffSessions: runtime.Sessions,
		Resources: func(clearID string) (any, error) {
			if clearID != "" {
				return broker.ClearLock(clearID)
			}
			return broker.Operate("00000000-0000-0000-0000-000000000000", "", resourcebroker.Operation{Action: "status"})
		},
		Hub: runtime.Hub, WithBossState: withBossState,
		ReadSettings: cfg.ReadSettings,
		History:      &backend.AgentHistoryBackend{DB: db, Sessions: runtime.Sessions},
		Enabled:      enabled,
		Activate:     func(context.Context) error { wake(); return nil },
		ConfigureProjectSubmission: func(ctx context.Context, caller, reference string, enabled *bool, branch *string) error {
			var authorize func(context.Context, *sql.Conn) error
			if caller != "" {
				lease, err := gate.TryObserve()
				if err != nil {
					return err
				}
				defer lease.Close()
				authorize = func(ctx context.Context, conn *sql.Conn) error {
					return lease.EnsureProjectConfigurationAuthorityInTransaction(ctx, conn, caller)
				}
			}
			projects, _ := runtime.Sessions.CatalogSnapshot()
			project, err := backend.ResolveSubmissionProject(ctx, projects, reference)
			if err != nil {
				return err
			}
			if err := runtime.Sessions.UpdateProjectSubmissionSettings(ctx, project.ID, project.Path, enabled, branch, authorize); err != nil {
				return err
			}
			runtime.Hub.BroadcastTaskStateChanged(nil)
			return nil
		},
		ListProjects: func(ctx context.Context, caller string) ([]backend.CanonicalBossProject, error) {
			if _, err := readAdvisoryState(ctx, caller, ""); err != nil {
				return nil, err
			}
			projects, _ := runtime.Sessions.CatalogSnapshot()
			return backend.CanonicalBossProjects(projects), nil
		},
		WriteAutomation: func(ctx context.Context, caller, action, id string, input json.RawMessage) (backend.AutomationDocument, error) {
			if err := ctx.Err(); err != nil {
				return backend.AutomationDocument{}, err
			}
			err := withCoordinatorState(ctx, caller, func(json.RawMessage) error {
				var err error
				publish := runtime.Hub.BroadcastAutomationsChanged
				switch action {
				case "pause", "resume":
					err = storage.SetStoredAutomationEnabled(automations.Path, id, action == "resume", time.Now(), publish)
				case "delete":
					err = storage.RemoveStoredAutomation(automations.Path, id, publish)
				case "create", "update":
					var definition map[string]json.RawMessage
					if err := json.Unmarshal(input, &definition); err != nil || definition == nil {
						return errors.New("invalid automation definition")
					}
					if action == "create" {
						delete(definition, "id")
						input, err = json.Marshal(definition)
					} else if len(definition["id"]) == 0 || string(definition["id"]) == "null" || string(definition["id"]) == `""` {
						return errors.New("automation update requires an ID")
					}
					if err == nil {
						_, err = storage.UpsertStoredAutomation(automations.Path, input, time.Now(), resourcebroker.NewReservationID, publish)
					}
				}
				return err
			})
			if err != nil {
				return backend.AutomationDocument{}, err
			}
			return automations.Read()
		},
		ListAutomations: func(ctx context.Context, caller string) (backend.AutomationDocument, error) {
			if _, err := readCoordinatorState(ctx, caller); err != nil {
				return backend.AutomationDocument{}, err
			}
			return automations.Read()
		},
		Roster: func(ctx context.Context, caller string) (string, error) {
			raw, err := readAdvisoryState(ctx, caller, "only the boss or a human can read the employee roster")
			if err != nil {
				return "", err
			}
			projects, sessions := runtime.Sessions.CatalogSnapshot()
			return boss.EmployeeRoster(raw, projects, sessions, uint64(time.Now().Unix()))
		},
		Context: func(ctx context.Context, caller string) (string, error) {
			raw, err := readAdvisoryState(ctx, caller, "")
			if err != nil {
				return "", err
			}
			projects, sessions := runtime.Sessions.CatalogSnapshot()
			doc, err := automations.Read()
			if err != nil {
				return "", err
			}
			return boss.ProjectWorkDigest(raw, projects, sessions, uint64(time.Now().Unix()), len(doc.Definitions))
		},
		FinalizePlan: func(ctx context.Context, op map[string]json.RawMessage) (any, error) {
			var result any
			var chat string
			err := runtime.WithTaskStateSave(func(_ map[string]string, commit func([]string, func() error) error) error {
				return commit(nil, func() error {
					var err error
					result, chat, err = gate.FinalizePlan(ctx, db, runtime.Sessions, op)
					return err
				})
			})
			if err != nil {
				return nil, err
			}
			runtime.Hub.BroadcastTaskStateChanged(nil)
			if chat != "" {
				_ = runtime.ScheduleAgentPrompt(chat)
				wake()
			}
			return result, nil
		},
		CreatePlan: func(ctx context.Context, caller string, p boss.PlanRequest) (any, any, error) {
			if err := p.Prepare(owner.Root()); err != nil {
				return nil, nil, err
			}
			return createBossSession(ctx, db, owner, runtime, gate, *p.Provider, p.Model, "autoAcceptEdits", "", caller, &p, cfg.ResolveBinary)
		},
		OpenCounsel: func(ctx context.Context, provider string, model *string, mode string) (any, any, error) {
			return openCounselChat(ctx, db, owner, runtime, gate, provider, model, mode)
		},
		Open:     openBoss,
		Snapshot: readState,
		Fallback: control,
	}
	var nextRetirement time.Time
	scheduler = backend.BossSchedulerConfig{
		Enabled: enabled,
		DB:      db, Gate: gate, Broker: broker,
		Select: func(ctx context.Context, candidate boss.QueuedEmployeeCandidate) (string, bool, error) {
			ticket, err := checkTicket(candidate.Record)
			if err != nil {
				return "", false, err
			}
			binary, err := cfg.ResolveBinary(ctx, ticket.Provider)
			if err != nil {
				return "", false, err
			}
			raw, err := readState(ctx)
			if err != nil {
				return "", false, err
			}
			chain, err := boss.FindChainBinding(raw, candidate.SessionID)
			return binary, chain != nil, err
		},
		Validate: func(_ context.Context, _ *sql.Conn, _, employee json.RawMessage) error {
			_, err := checkTicket(employee)
			return err
		},
		Settle: func(context.Context, *boss.PromptAuthorityLease, boss.QueuedDispatchResult, backend.BossPromptAcceptance, error) error {
			return nil
		},
		Reconcile: func(ctx context.Context) error {
			raw, err := readState(ctx)
			if err != nil || len(raw) == 0 {
				return err
			}
			var roster struct {
				boss.CoordinatorRoster
				Employees []struct {
					SessionID            string
					ResourceRelease      string
					PermissionTransition *json.RawMessage
					ModelTransition      *json.RawMessage
					WorkspaceChange      *json.RawMessage
					Ticket               struct{ PendingResources *json.RawMessage }
				}
				ResourcePolicy struct{ Host json.RawMessage }
			}
			if err = json.Unmarshal(raw, &roster); err != nil {
				return err
			}
			// Avoid competing with a new summon when there is no broker policy
			// to apply. Always reread under authority before a broker mutation.
			if host := roster.ResourcePolicy.Host; len(host) != 0 && string(host) != "null" {
				release, err := gate.TryMutation()
				if err != nil {
					return err
				}
				current, err := readState(ctx)
				if err == nil && len(current) > 0 {
					_, err = boss.ReconcileHostResourcePolicy(broker, current)
				}
				release()
				if err != nil {
					return err
				}
			}
			if err = archiveGracedPlans(ctx, db, runtime, gate, roster.CoordinatorRoster, uint64(time.Now().Unix())); err != nil {
				fmt.Fprintln(stderr, "Boss planning archive:", err)
			}
			_, stopErr := settlePendingStops(ctx, raw, "")
			for _, employee := range roster.Employees {
				if employee.ResourceRelease == "" && employee.PermissionTransition == nil && employee.ModelTransition == nil && employee.WorkspaceChange == nil && employee.Ticket.PendingResources == nil {
					continue
				}
				release, err := runtime.LockBossTaskLifecycles(ctx, employee.SessionID)
				if err != nil {
					return err
				}
				if employee.ResourceRelease != "" {
					err = gate.FinishResourceRelease(ctx, db, employee.SessionID, employee.ResourceRelease, broker)
				} else if employee.PermissionTransition != nil {
					err = finishPermissions(ctx, employee.SessionID)
				} else if employee.ModelTransition != nil {
					err = runtime.FinishBossModelChange(ctx, db, gate, broker, employee.SessionID)
				} else if employee.WorkspaceChange != nil {
					err = runtime.FinishBossWorkspaceChange(ctx, db, gate, broker, employee.SessionID)
				} else {
					err = gate.RetryEmployeeResources(ctx, db, employee.SessionID, broker, func(id string) error { return runtime.AnchorBossResourceUpdate(ctx, broker, employee.SessionID, id) })
				}
				release()
				if err != nil {
					fmt.Fprintln(stderr, "Boss employee recovery:", err)
				}
			}
			if err = gate.DeliverPlanBlockers(ctx, db, raw, runtime.Sessions, runtime.DeliverBossReport); err != nil {
				fmt.Fprintln(stderr, "Boss plan blocker delivery:", err)
			}
			if roster.Counsel.SessionID != "" && counselEnabled() {
				if _, err = gate.ReconcileCounselDelivery(ctx, db, raw, runtime.CommitCounselNote); err != nil && !errors.Is(err, boss.ErrPromptAuthorityBusy) {
					fmt.Fprintln(stderr, "Counsel delivery confirmation:", err)
				}
			}
			if cfg.ReadSettings != nil && roster.Counsel.SessionID != "" {
				if err = runtime.ResumeBossReport(ctx, roster.Counsel.SessionID, cfg.ResolveBinary, cfg.ReadSettings); err != nil {
					fmt.Fprintln(stderr, "Counsel approval recovery:", err)
				}
			}
			if cfg.ReadSettings != nil && roster.SessionID != "" {
				if err = runtime.ResumeBossReport(ctx, roster.SessionID, cfg.ResolveBinary, cfg.ReadSettings); err != nil {
					// A missing chat provider must not strand unrelated employee dispatch.
					fmt.Fprintln(stderr, "Boss report recovery:", err)
				}
			}
			if now := time.Now(); !now.Before(nextRetirement) {
				if err = gate.RetireExpired(ctx, db, raw, uint64(now.Unix())); err != nil {
					fmt.Fprintln(stderr, "Boss employee retirement:", err)
				} else {
					nextRetirement = now.Add(time.Minute)
				}
			}
			return stopErr
		},
		Recovery: func(ctx context.Context, candidate boss.QueuedEmployeeCandidate) (*storage.StableAdmissionOptions, *boss.ChainWorkspaceEvidence, error) {
			ticket, err := checkTicket(candidate.Record)
			if err != nil {
				return nil, nil, err
			}
			row, columns, err := runtime.Sessions.BeginSessionUpdate(ctx, candidate.SessionID)
			if err != nil {
				return nil, nil, err
			}
			if !columns.BossManaged || columns.ArchivedAt != nil {
				return nil, nil, errors.New("Boss task is unavailable")
			}
			var mode string
			if err = json.Unmarshal(row["runtime_mode"], &mode); err != nil {
				return nil, nil, err
			}
			cwd := ticket.Project
			var workspace struct {
				Kind, Path string
				AdoptedBy  *string
			}
			if raw := row["workspace"]; len(raw) != 0 {
				if err := json.Unmarshal(raw, &workspace); err != nil {
					return nil, nil, err
				}
				if workspace.Kind == "worktree" && workspace.AdoptedBy == nil {
					cwd = workspace.Path
				} else if workspace.Kind != "" && workspace.Kind != "local" {
					return nil, nil, errors.New("Boss workspace is unavailable")
				}
			}
			if err := boss.ValidateAssistantLaunch(candidate.Record, mode, workspace.Kind); err != nil {
				return nil, nil, err
			}
			cwd, err = cfg.ValidatePath(cwd)
			if err != nil {
				return nil, nil, err
			}
			binary, err := cfg.ResolveBinary(ctx, ticket.Provider)
			if err != nil {
				return nil, nil, err
			}
			return &storage.StableAdmissionOptions{Provider: ticket.Provider, Model: &ticket.Model, ReasoningEffort: ticket.ReasoningEffort, ServiceTier: ticket.ServiceTier, ContextWindow: ticket.ContextWindow, Mode: mode, CWD: cwd, Binary: binary,
				BossAuthorize: func(ctx context.Context, conn *sql.Conn) error {
					return owner.ValidateBossConnection(ctx, conn)
				}}, nil, nil
		},
		Finish: func(ctx context.Context) error {
			return errors.Join(blockers.Flush(ctx, db, gate), deliverBossAssistantAnswers(ctx, db, runtime, gate, broker))
		},
		NextCheck: func(context.Context) time.Duration { return time.Second },
		Report:    func(err error) { fmt.Fprintln(stderr, "Boss scheduler:", err) },
	}
	// The notification runs after the transcript commit and may still hold
	// the Boss lease. Capture off that path and join all work on shutdown.
	var captureMu sync.Mutex
	var captures sync.WaitGroup
	slots := make(chan struct{}, 32)
	runtime.Start.CaptureInstruction = func(task, message, text string) {
		captureMu.Lock()
		defer captureMu.Unlock()
		if workerCtx.Err() != nil {
			return
		}
		select {
		case slots <- struct{}{}:
		default:
			return
		}
		leave, err := runtime.IdleGate.Enter()
		if err != nil {
			<-slots
			return
		}
		captures.Add(1)
		go func() {
			defer captures.Done()
			defer leave()
			defer func() { <-slots }()
			err := gate.CaptureInstructionCandidate(workerCtx, db, task, message, text, runtime.Start.ClassifyInstruction)
			if err != nil && workerCtx.Err() == nil {
				fmt.Fprintln(stderr, "Boss instruction candidate:", err)
			}
		}()
	}
	worker, err = runtime.StartBossDispatchScheduler(workerCtx, scheduler)
	if err != nil {
		stop()
		return nil, err
	}
	return func() {
		captureMu.Lock()
		stop()
		captureMu.Unlock()
		captures.Wait()
		<-worker.Done()
	}, nil
}

// Queue drains briefly hold authority while checking reports. Never wait
// for that authority with a task lifecycle held. Retry only acquisition,
// before evaluating the input or writing a delivery receipt.
func acquireEmployeeInput(ctx context.Context, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, task string) (*boss.PromptAuthorityLease, func(), error) {
	for {
		release, err := runtime.LockBossTaskLifecycles(ctx, task)
		if err != nil {
			return nil, nil, err
		}
		lease, err := gate.TryObserve()
		if err == nil {
			return lease, release, nil
		}
		release()
		if !errors.Is(err, boss.ErrPromptAuthorityBusy) {
			return nil, nil, err
		}
		select {
		case <-ctx.Done():
			return nil, nil, ctx.Err()
		case <-time.After(15 * time.Millisecond):
		}
	}
}

func BossStartNow(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, wake func(), caller, task string) (backend.BossSummonResult, error) {
	var result backend.BossSummonResult
	if caller != "" {
		return result, errors.New("Boss start-now requires a human client")
	}
	release, err := runtime.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return result, err
	}
	defer release()
	lease, err := gate.TryObserve()
	if err != nil {
		return result, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return result, err
	}
	flagged, err := lease.ForceStartQueuedEmployee(ctx, conn, task, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil })
	if err = errors.Join(err, conn.Close()); err != nil {
		return result, err
	}
	raw, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		return result, err
	}
	result, err = BossSummonView(raw, task)
	lease.Close()
	if flagged {
		if err := runtime.MemoryRecovery.UserResume(task); err != nil {
			return result, err
		}
		wake()
	}
	return result, err
}

func BossSummonView(raw json.RawMessage, id string) (backend.BossSummonResult, error) {
	view, err := boss.ReadSummonAdmission(raw, id)
	if err != nil {
		return backend.BossSummonResult{}, err
	}
	var employee struct {
		State   string
		Expired bool
		Ticket  *backend.BossSummonAdmission
	}
	if err = json.Unmarshal(view.Employee, &employee); err != nil {
		return backend.BossSummonResult{}, err
	}
	if employee.Expired {
		employee.State = "expired"
	}
	if employee.Ticket != nil {
		employee.Ticket.QueuePosition = view.QueuePosition
	}
	return backend.BossSummonResult{SessionID: id, State: employee.State, Admission: employee.Ticket}, nil
}
