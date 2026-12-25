//go:build darwin || linux

package storage

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestResourceStopRetriesCleanupAndFencesLateStart(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	for _, schema := range []string{stableResourceStopSchema, stableResourceEventSchema, stableResourceTurnSchema} {
		if _, err := conn.ExecContext(ctx, schema); err != nil {
			t.Fatal(err)
		}
	}
	owner := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1}
	turn := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_turns VALUES(?,?,?,?,'idle','',0,'','','','')`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	insert := func(seq int, kind, id string) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,?,?,?)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, seq, kind, id); err != nil {
			t.Fatal(err)
		}
	}
	insert(1, "turnStarted", turn)
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(owner.SessionID, turn, resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil {
		t.Fatalf("acquire: %+v %v", status, err)
	}
	if _, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err == nil {
		t.Fatal("processed event before stop cleanup")
	}
	lost := func(task, scope string) error {
		if err := broker.CancelScope(task, scope); err != nil {
			return err
		}
		return errors.New("lost result")
	}
	if _, err := ProcessStableResourceStop(ctx, conn, owner, lost); err == nil {
		t.Fatal("lost cleanup result accepted")
	}
	state, err := LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || !state.StopCleanupPending || state.StopTurnID != turn {
		t.Fatalf("missing stop fence: %+v %v", state, err)
	}
	if processed, err := ProcessStableResourceStop(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("retry: %v", err)
	}
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("late start: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "interrupted" || state.StopCleanupPending || state.TurnID != turn {
		t.Fatalf("late start reopened stopped turn: %+v %v", state, err)
	}
	insert(2, "turnCancelled", turn)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("terminal: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.StopTurnID != "" {
		t.Fatalf("stop not retired: %+v %v", state, err)
	}
	status, err = broker.Operate(owner.SessionID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived cleanup: %+v %v", status, err)
	}
	next := "50000000-0000-4000-8000-000000000002"
	insert(3, "turnStarted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("next turn: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, next); err != nil {
		t.Fatal(err)
	}
	if processed, err := ProcessStableResourceStop(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("stop open turn: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "interrupted" || state.TurnID != next {
		t.Fatalf("open stopped turn not fenced: %+v %v", state, err)
	}
	insert(4, "turnCompleted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("completed stopped turn: %v", err)
	}
}

func TestManagedResourceLifecycleRecoversStopBeforeServing(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := WatchStableResourceLifecycle(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	id, err := resourcebroker.NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	scope, err := PrepareStableResourceCandidate(ctx, conn, row, id)
	if err != nil || scope != "" {
		t.Fatalf("prepare unscoped acquisition: %q %v", scope, err)
	}
	if _, err = broker.Operate(row.SessionID, scope, resourcebroker.Operation{Action: "acquire", ID: id, Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	unused, err := resourcebroker.NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	if _, err = PrepareStableResourceCandidate(ctx, conn, row, unused); err != nil {
		t.Fatal(err)
	}
	if _, err = PrepareStableResourceCandidate(ctx, conn, row, unused); err == nil {
		t.Fatal("duplicate acquisition identity accepted")
	}
	foreign := row
	foreign.RuntimeSessionID = "40000000-0000-4000-8000-000000000002"
	if _, err = PrepareStableResourceCandidate(ctx, conn, foreign, "60000000-0000-4000-8000-000000000001"); err == nil {
		t.Fatal("foreign runtime acquired candidate")
	}
	turn := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, stableResourceStopSchema); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,1,'turnStarted',?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	if _, err = PrepareStableResourceCandidate(ctx, conn, row, "60000000-0000-4000-8000-000000000002"); err == nil {
		t.Fatal("pending lifecycle accepted acquisition")
	}
	live := NewLiveSessions(db)
	manager := NewStableRuntimeManager(live, nil)
	if err = manager.ConfigureResourceBroker(ctx, broker, func(err error) { t.Errorf("resource cleanup: %v", err) }); err != nil {
		t.Fatal(err)
	}
	managed := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: &StableAttachment{row: row, live: live}}
	manager.attachments[row.SessionID] = managed
	if err = managed.EnableResourceLifecycle(ctx, func(task, scope string) error {
		if err := broker.CancelScope(task, scope); err != nil {
			return err
		}
		return errors.New("lost cleanup result")
	}); err == nil {
		t.Fatal("uncertain cleanup enabled lifecycle")
	}
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil || !state.StopCleanupPending {
		t.Fatalf("failed cleanup lost its fence: %+v %v", state, err)
	}
	if err = managed.EnableResourceLifecycle(ctx, broker.CancelScope); err == nil {
		t.Fatal("prepared candidates were ignored")
	}
	if err = managed.EnableResourceLifecycle(ctx, broker.CancelScope, func(task, candidate string) error {
		if err := broker.CancelPrepared(task, candidate); err != nil {
			return err
		}
		return errors.New("lost candidate cleanup result")
	}); err == nil {
		t.Fatal("uncertain candidate cleanup enabled lifecycle")
	}
	if err = managed.EnableResourceLifecycle(ctx, broker.CancelScope, broker.CancelPrepared); err != nil {
		t.Fatal(err)
	}
	runtimeID := "70000000-0000-4000-8000-000000000001"
	managed.ingressRuntime = runtimeID
	managed.ingress = &stableIngressWorker{cancel: func() {}}
	if err = managed.BindResourceOwner(ctx, broker, 0); err == nil {
		t.Fatal("resource owner was bound after ingress started")
	}
	managed.ingress = nil
	if err = managed.BindResourceOwner(ctx, broker, 0); err != nil {
		t.Fatal(err)
	}
	if _, _, _, _, err = manager.LeaseResourceOwner(ctx, row.SessionID, "70000000-0000-4000-8000-000000000002"); err == nil {
		t.Fatal("different runtime leased authority")
	}
	leased, _, prepare, release, err := manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = leased.AcquisitionScope(); err == nil {
		t.Fatal("stopped turn acquired authority")
	}
	if _, err = prepare(ctx, "60000000-0000-4000-8000-000000000003"); err == nil {
		t.Fatal("stopped turn prepared acquisition")
	}
	waiting := make(chan struct{})
	acquired := make(chan error, 1)
	go func() {
		close(waiting)
		_, _, _, done, e := manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
		if e == nil {
			done()
		}
		acquired <- e
	}()
	<-waiting
	select {
	case err := <-acquired:
		t.Fatalf("second lease escaped held task gate: %v", err)
	case <-time.After(30 * time.Millisecond):
	}
	release()
	release()
	select {
	case err := <-acquired:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		t.Fatal("second lease did not resume")
	}
	if _, err = prepare(ctx, "60000000-0000-4000-8000-000000000004"); err == nil {
		t.Fatal("released lease prepared acquisition")
	}
	state, err = LoadStableResourceTurn(ctx, conn, row)
	if err != nil || state.Phase != "interrupted" || state.TurnID != turn || state.StopCleanupPending {
		t.Fatalf("stop recovery not complete: %+v %v", state, err)
	}
	status, err := broker.Operate(row.SessionID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived recovery: %+v %v", status, err)
	}
	insert := func(seq int, kind, id string) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,?,?,?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, 1, seq, kind, id); err != nil {
			t.Fatal(err)
		}
	}
	insert(2, "turnCancelled", turn)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, broker.CancelScope, broker.CancelPrepared); err != nil || !processed {
		t.Fatalf("finish old turn: %v", err)
	}
	next := "50000000-0000-4000-8000-000000000002"
	insert(3, "turnStarted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, broker.CancelScope, broker.CancelPrepared); err != nil || !processed {
		t.Fatalf("start next turn: %v", err)
	}
	controller := &runtimeipc.SharedController{}
	ref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	requestID := "80000000-0000-4000-8000-000000000001"
	managed.mu.Lock()
	managed.owner = controller
	managed.ingress = &stableIngressWorker{cancel: func() {}, session: ref}
	managed.attachment.gate.active = next
	if err = managed.drainResourceLifecycleLocked(ctx); err != nil {
		managed.mu.Unlock()
		t.Fatal(err)
	}
	manager.mu.Lock()
	manager.indexIngressLocked(managed)
	manager.mu.Unlock()
	managed.mu.Unlock()
	route := manager.IngressRoute(controller, func(ctx context.Context, task, runtime string, _ runtimeipc.ForwardedRequest) json.RawMessage {
		owner, _, prepare, held := IngressResourceLease(ctx, manager, task, runtime, requestID, "acquire")
		if !held || owner == nil || prepare == nil {
			t.Error("missing ingress resource lease")
			return nil
		}
		if other, _, _, present := IngressResourceLease(ctx, manager, task, runtime, "80000000-0000-4000-8000-000000000002", "acquire"); !present || other != nil {
			t.Error("lease accepted another request")
		}
		if other, _, _, present := IngressResourceLease(ctx, nil, task, runtime, requestID, "acquire"); !present || other != nil {
			t.Error("lease accepted an unconfigured manager")
		}
		if scope, e := owner.AcquisitionScope(); e != nil || scope != next {
			t.Errorf("wrong ingress scope: %q %v", scope, e)
		}
		return json.RawMessage(`{"outcome":"completed","result":null}`)
	})
	request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: ref, Class: "cli", Subject: json.RawMessage(`{"type":"agentResources","operation":{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":1}}`)}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='invalid' WHERE task_id=?`, row.SessionID); err != nil {
		t.Fatal(err)
	}
	failedRequest := request
	failedRequest.RequestID = "80000000-0000-4000-8000-000000000004"
	task, session, failure, releaseFailure := route(ctx, failedRequest, false)
	if failure == nil || releaseFailure == nil {
		t.Fatal("persistent preflight error was silently deferred")
	}
	outcome := ServeStableIngress(ctx, db, task, session, failedRequest, 42, failure)
	releaseFailure()
	if !strings.Contains(string(outcome), `"outcome":"failed"`) || !strings.Contains(string(outcome), "resource preflight requires reconciliation") {
		t.Fatalf("preflight failure: %s", outcome)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='open' WHERE task_id=?`, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if replay := ServeStableIngress(ctx, db, task, session, failedRequest, 43, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		t.Fatal("failed preflight was reexecuted")
		return nil
	}); string(replay) != string(outcome) {
		t.Fatalf("preflight failure replay: %s", replay)
	}
	if _, _, err := manager.holdIngressResource(ctx, &runtimeipc.SharedController{}, row.SessionID, runtimeID, requestID, ref, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }); !errors.Is(err, errIngressResourceDeferred) {
		t.Fatalf("foreign controller was not deferred: %v", err)
	}
	_, _, run, releaseRoute := route(ctx, request, false)
	if run == nil || releaseRoute == nil {
		t.Fatal("observed turn did not acquire ingress lease")
	}
	_ = run(ctx, request)
	blocked := make(chan error, 1)
	injectedRemoval := errors.New("injected removal")
	go func() {
		blocked <- manager.WithTaskResourceRemoval([]string{row.SessionID}, func() error { return injectedRemoval })
	}()
	select {
	case e := <-blocked:
		releaseRoute()
		t.Fatalf("removal passed ingress lease: %v", e)
	case <-time.After(30 * time.Millisecond):
	}
	releaseRoute()
	if e := <-blocked; !errors.Is(e, injectedRemoval) {
		t.Fatalf("failed removal: %v", e)
	}
	managed.mu.Lock()
	manager.mu.Lock()
	manager.unindexIngressLocked(managed)
	manager.mu.Unlock()
	managed.ingress = nil
	managed.attachment.gate.active = ""
	managed.mu.Unlock()
	nextID, err := resourcebroker.NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	leased, _, prepare, release, err = manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
	if err != nil {
		t.Fatal(err)
	}
	scope, err = prepare(ctx, nextID)
	if err != nil || scope != next {
		t.Fatalf("prepare scoped acquisition: %q %v", scope, err)
	}
	if _, err = leased.Operate(resourcebroker.Operation{Action: "acquire", ID: nextID, Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "next", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	release()
	insert(4, "turnCompleted", turn)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, broker.CancelScope, broker.CancelPrepared); err != nil || !processed {
		t.Fatalf("stale completion: %v", err)
	}
	status, err = broker.Operate(row.SessionID, "", resourcebroker.Operation{Action: "lease_status", ID: nextID})
	if err != nil || len(status.Reservations) == 0 {
		t.Fatalf("stale completion cancelled next turn: %+v %v", status, err)
	}
	insert(5, "turnCompleted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, broker.CancelScope, broker.CancelPrepared); err != nil || !processed {
		t.Fatalf("next terminal cleanup: %v", err)
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT COUNT(*) FROM go_stable_resource_candidates`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("candidate cleanup incomplete: %d %v", count, err)
	}
	lastID, err := resourcebroker.NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	managed.attachment.gate.active = "50000000-0000-4000-8000-000000000003"
	if _, _, err := manager.holdIngressResource(ctx, controller, row.SessionID, runtimeID, "80000000-0000-4000-8000-000000000003", ref, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }); !errors.Is(err, errIngressResourceDeferred) {
		t.Fatalf("unobserved active turn was not deferred: %v", err)
	}
	_, _, earlyPrepare, earlyRelease, err := manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = earlyPrepare(ctx, lastID); err == nil {
		earlyRelease()
		t.Fatal("unobserved active turn acquired an unscoped candidate")
	}
	earlyRelease()
	managed.attachment.gate.active = ""
	leased, _, prepare, release, err = manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
	if err != nil {
		t.Fatal(err)
	}
	scope, err = prepare(ctx, lastID)
	if err != nil || scope != "" {
		t.Fatalf("prepare after turn: %q %v", scope, err)
	}
	if _, err = leased.Operate(resourcebroker.Operation{Action: "acquire", ID: lastID, Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "unscoped", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	injected := errors.New("removal failed")
	started, finished := make(chan struct{}), make(chan error, 1)
	go func() {
		close(started)
		finished <- manager.WithTaskResourceRemoval([]string{row.SessionID}, func() error { return injected })
	}()
	<-started
	select {
	case e := <-finished:
		t.Fatalf("removal passed the in-flight resource operation: %v", e)
	case <-time.After(30 * time.Millisecond):
	}
	release()
	if err = <-finished; !errors.Is(err, injected) {
		t.Fatalf("failed removal: %v", err)
	}
	_, _, _, release, err = manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID)
	if err != nil {
		t.Fatalf("failed removal retired resource owner: %v", err)
	}
	release()
	if err = manager.WithTaskResourceRemoval([]string{row.SessionID, row.SessionID}, func() error { return nil }); err != nil {
		t.Fatal(err)
	}
	if _, _, _, release, err = manager.LeaseResourceOwner(ctx, row.SessionID, runtimeID); err == nil {
		release()
		t.Fatal("committed removal left resource owner active")
	}
	insert(6, "terminated", "")
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, broker.CancelScope, broker.CancelPrepared); err != nil || !processed {
		t.Fatalf("termination cleanup: %v", err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT COUNT(*) FROM go_stable_resource_candidates`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("termination left candidates: %d %v", count, err)
	}
	status, err = broker.Operate(row.SessionID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("termination left reservation: %+v %v", status, err)
	}
}
