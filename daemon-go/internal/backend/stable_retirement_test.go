package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type retirementOwner struct {
	stopFixture
	closed atomic.Int32
}

func (o *retirementOwner) Close() error { o.closed.Add(1); return nil }

type lateReplayOwner struct{ retirementOwner }

func (o *lateReplayOwner) StopProviderSessionForSwitch(context.Context, string) (runtimeipc.CommandReceipt, error) {
	return runtimeipc.CommandReceipt{}, storage.ErrSwitchReplayPending
}
func (o *lateReplayOwner) ReplayStoppedProviderSwitch(_ context.Context, _, _ uint64, _ func() (string, error), notify func([]storage.StableDriverEvent)) error {
	notify([]storage.StableDriverEvent{{Kind: "textDelta", Payload: json.RawMessage(`"late"`)}, {Kind: "processExited", Payload: json.RawMessage(`null`)}})
	return storage.ErrSwitchReplayChanged
}

func TestSwitchReplayRetiresRouteAndReportsStaleHandoff(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	row := storage.StableLink{SessionID: fixtureID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	if err = storage.SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	b := &StableRuntimeBackend{Hub: hub, Sessions: storage.NewLiveSessions(db), Now: func() uint64 { return 5 }}
	owner := &lateReplayOwner{retirementOwner: retirementOwner{stopFixture: stopFixture{task: fixtureID}}}
	if err = b.Bind(fixtureID, row.RuntimeSessionID, owner); err != nil {
		t.Fatal(err)
	}
	err = b.WithProviderSwitch(ctx, fixtureID, "00000000-0000-4000-8000-000000000004", func(stop func() error) error { return stop() })
	if !errors.Is(err, storage.ErrSwitchReplayChanged) || owner.closed.Load() != 1 {
		t.Fatalf("switch=%v closed=%d", err, owner.closed.Load())
	}
	b.mu.Lock()
	route := b.routes[fixtureID]
	b.mu.Unlock()
	if route != nil {
		t.Fatal("stopped route was retained")
	}
	for _, kind := range []string{"textDelta", "processExited"} {
		select {
		case msg := <-sub.Messages:
			if msg.Event.Kind != kind {
				t.Fatalf("event=%s, want %s", msg.Event.Kind, kind)
			}
		case <-time.After(time.Second):
			t.Fatalf("missing %s", kind)
		}
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("duplicate exit: %+v", msg)
	default:
	}
}

func TestRecoveredStoppedStartPublishesAndRetiresRoute(t *testing.T) {
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	b := &StableRuntimeBackend{Hub: hub, Now: func() uint64 { return 5 }}
	owner := &lateReplayOwner{retirementOwner: retirementOwner{stopFixture: stopFixture{task: fixtureID}}}
	err = b.recoverStoppedStart(context.Background(), fixtureID, runtime, owner)
	if !errors.Is(err, storage.ErrSwitchReplayChanged) || owner.closed.Load() != 1 {
		t.Fatalf("recovery=%v closed=%d", err, owner.closed.Load())
	}
	if b.routes[fixtureID] != nil {
		t.Fatal("recovery left a route")
	}
	for _, kind := range []string{"textDelta", "processExited"} {
		select {
		case msg := <-sub.Messages:
			if msg.Event.Kind != kind {
				t.Fatalf("event=%s, want %s", msg.Event.Kind, kind)
			}
		case <-time.After(time.Second):
			t.Fatalf("missing %s", kind)
		}
	}
	select {
	case msg := <-sub.Messages:
		t.Fatalf("duplicate exit: %+v", msg)
	default:
	}
}

func TestTaskStateSaveGateFencesRuntimeAndRetiresAfterCommit(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000031"
	const runtime = "00000000-0000-4000-8000-000000000032"
	const replacement = "00000000-0000-4000-8000-000000000033"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sessions := storage.NewLiveSessions(nil)
	b := &StableRuntimeBackend{Hub: hub, Sessions: sessions}
	owner := &retirementOwner{stopFixture: stopFixture{task: task}}
	if err := b.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	injected := errors.New("commit failed")
	err = b.WithTaskStateSave(func(active map[string]string, commit func([]string, func() error) error) error {
		if active[task] != runtime {
			t.Fatal("runtime snapshot missing")
		}
		return commit([]string{task}, func() error { return injected })
	})
	if !errors.Is(err, injected) || owner.closed.Load() != 0 {
		t.Fatalf("failed save retired route: %v", err)
	}
	removal, err := sessions.BeginSessionRemoval(context.Background(), task)
	if err != nil {
		t.Fatal(err)
	}
	entered, proceed := make(chan struct{}), make(chan struct{})
	done := make(chan error, 1)
	go func() {
		done <- b.WithTaskStateSave(func(active map[string]string, commit func([]string, func() error) error) error {
			close(entered)
			<-proceed
			return commit([]string{task}, func() error { return sessions.CommitSessionRemoval(context.Background(), removal) })
		})
	}()
	<-entered
	replaced := make(chan error, 1)
	go func() { replaced <- b.Bind(task, replacement, &retirementOwner{stopFixture: stopFixture{task: task}}) }()
	select {
	case err := <-replaced:
		close(proceed)
		t.Fatalf("replacement escaped save gate: %v", err)
	case <-time.After(25 * time.Millisecond):
	}
	close(proceed)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if err := <-replaced; err == nil {
		t.Fatal("removed task accepted replacement")
	}
	if owner.closed.Load() != 1 {
		t.Fatalf("route closed %d times", owner.closed.Load())
	}
}

func TestRemovalPathsRequireOneResourceManager(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000031"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	live := storage.NewLiveSessions(nil)
	first := storage.NewStableRuntimeManager(live, nil)
	second := storage.NewStableRuntimeManager(live, nil)
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &StableStartConfig{Manager: first}, ResourceManager: second}
	called := false
	commit := func() error { called = true; return nil }
	if err := b.RetireRuntimeSet([]string{task}, commit); err == nil || called {
		t.Fatal("task removal bypassed conflicting resource managers")
	}
	if err := b.WithTaskStateSave(func(_ map[string]string, save func([]string, func() error) error) error {
		return save([]string{task}, commit)
	}); err == nil || called {
		t.Fatal("task-state cascade bypassed conflicting resource managers")
	}
	b.ResourceManager = first
	if err := b.RetireRuntimeSet([]string{task}, commit); err != nil || !called {
		t.Fatalf("coordinated task removal: %v", err)
	}
}

func TestRetirementFencesReplacementAndPreservesRoutesOnFailure(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const replacement = "00000000-0000-4000-8000-000000000003"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sessions := storage.NewLiveSessions(nil)
	b := &StableRuntimeBackend{Hub: hub, Sessions: sessions}
	old := &retirementOwner{stopFixture: stopFixture{task: task}}
	if err = b.Bind(task, runtime, old); err != nil {
		t.Fatal(err)
	}
	injected := errors.New("failed persistence")
	if err = b.RetireRuntimeSet([]string{task}, func() error { return injected }); !errors.Is(err, injected) {
		t.Fatalf("lost transaction error: %v", err)
	}
	b.mu.Lock()
	stillBound := b.routes[task] != nil
	b.mu.Unlock()
	if !stillBound || old.closed.Load() != 0 {
		t.Fatal("failed removal retired the runtime")
	}
	plan, err := sessions.BeginSessionRemoval(context.Background(), task)
	if err != nil {
		t.Fatal(err)
	}
	entered, proceed := make(chan struct{}), make(chan struct{})
	done := make(chan error, 1)
	go func() {
		done <- b.RetireRuntimeSet([]string{task, task}, func() error {
			close(entered)
			<-proceed
			return sessions.CommitSessionRemoval(context.Background(), plan)
		})
	}()
	<-entered
	replacementDone := make(chan error, 1)
	go func() {
		replacementDone <- b.Bind(task, replacement, &retirementOwner{stopFixture: stopFixture{task: task}})
	}()
	select {
	case err := <-replacementDone:
		close(proceed)
		t.Fatalf("replacement passed the retirement gate: %v", err)
	case <-time.After(25 * time.Millisecond):
	}
	close(proceed)
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	if err = <-replacementDone; err == nil {
		t.Fatal("removed task accepted a new runtime")
	}
	if old.closed.Load() != 1 {
		t.Fatalf("old route closed %d times", old.closed.Load())
	}
	b.mu.Lock()
	stillBound = b.routes[task] != nil
	b.mu.Unlock()
	if stillBound {
		t.Fatal("removed task retained its route")
	}
}

type blockingRetirementOwner struct {
	stopFixture
	entered, proceed chan struct{}
}

func (o *blockingRetirementOwner) PollAndNotify(_ context.Context, _, _, _ uint64, _ func() (string, error), notify func([]storage.StableDriverEvent), _ func() bool) (storage.StablePageResult, error) {
	close(o.entered)
	<-o.proceed
	notify([]storage.StableDriverEvent{{Kind: "textDelta", Payload: json.RawMessage(`"before removal"`), Replayable: true}})
	return storage.StablePageResult{Committed: true}, nil
}

func TestTaskStateSaveWaitsForInFlightRuntimeEvent(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000041"
	const runtime = "00000000-0000-4000-8000-000000000042"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub}
	owner := &blockingRetirementOwner{stopFixture: stopFixture{task: task}, entered: make(chan struct{}), proceed: make(chan struct{})}
	if err := b.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	poll := make(chan error, 1)
	go func() { _, err := b.PollRuntime(context.Background(), task, runtime); poll <- err }()
	<-owner.entered
	entered, done := make(chan struct{}), make(chan error, 1)
	go func() {
		done <- b.WithTaskStateSave(func(active map[string]string, commit func([]string, func() error) error) error {
			close(entered)
			return commit(nil, func() error { return nil })
		})
	}()
	select {
	case <-entered:
		t.Fatal("save raced an in-flight event")
	case <-time.After(25 * time.Millisecond):
	}
	close(owner.proceed)
	if err := <-poll; err != nil {
		t.Fatal(err)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
func TestRetirementWaitsForInFlightEventApplication(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000011"
	const runtime = "00000000-0000-4000-8000-000000000012"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub}
	owner := &blockingRetirementOwner{stopFixture: stopFixture{task: task}, entered: make(chan struct{}), proceed: make(chan struct{})}
	if err := b.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	pollDone := make(chan error, 1)
	go func() { _, err := b.PollRuntime(context.Background(), task, runtime); pollDone <- err }()
	<-owner.entered
	committed := make(chan struct{})
	retired := make(chan error, 1)
	go func() { retired <- b.RetireRuntimeSet([]string{task}, func() error { close(committed); return nil }) }()
	select {
	case <-committed:
		t.Fatal("retirement committed during an in-flight event")
	case <-time.After(25 * time.Millisecond):
	}
	close(owner.proceed)
	if err := <-pollDone; err != nil {
		t.Fatal(err)
	}
	if err := <-retired; err != nil {
		t.Fatal(err)
	}
	if _, err := b.PollRuntime(context.Background(), task, runtime); err == nil {
		t.Fatal("retired runtime still accepts events")
	}
}

func TestRemoveSessionTreeDetachesItsRuntime(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000021"
	const runtime = "00000000-0000-4000-8000-000000000022"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sessions := storage.NewLiveSessions(nil)
	root := t.TempDir()
	pool := filepath.Join(root, "scratch", task)
	if err := os.MkdirAll(pool, 0755); err != nil {
		t.Fatal(err)
	}
	generated := filepath.Join(root, "plan-delivery", task)
	if err := os.MkdirAll(generated, 0755); err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub, Sessions: sessions, Scratch: storage.NewScratchStore(root, sessions), Plans: storage.NewPlanDeliveryStore(root, sessions)}
	owner := &retirementOwner{stopFixture: stopFixture{task: task}}
	if err := b.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	request := transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"removeSession"}`)}
	if _, err := b.Handle(context.Background(), request, task); err == nil {
		t.Fatal("scoped agent removed a task")
	}
	if owner.closed.Load() != 0 {
		t.Fatal("rejected removal detached the runtime")
	}
	response, err := b.Handle(context.Background(), request, "")
	if err != nil || string(response) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("removeSession: %s %v", response, err)
	}
	if owner.closed.Load() != 1 {
		t.Fatal("runtime stream was not detached")
	}
	if _, err := os.Stat(pool); !os.IsNotExist(err) {
		t.Fatalf("removed task scratch remains: %v", err)
	}
	if _, err := os.Stat(generated); !os.IsNotExist(err) {
		t.Fatalf("removed task generated plans remain: %v", err)
	}
	if removed, err := sessions.SessionRemoved(task); err != nil || !removed {
		t.Fatalf("task was not fenced: %v", err)
	}
}

func TestCloseSessionFencesStaleRuntime(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const current = "00000000-0000-4000-8000-000000000002"
	const stale = "00000000-0000-4000-8000-000000000003"
	for _, expected := range []string{current, nilTask} {
		t.Run(expected, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			b := &StableRuntimeBackend{Hub: hub}
			owner := &retirementOwner{stopFixture: stopFixture{task: task}}
			if err := b.Bind(task, current, owner); err != nil {
				t.Fatal(err)
			}
			ctx := context.Background()
			req := transport.Request{SessionID: task, RuntimeID: stale, Command: json.RawMessage(`{"type":"closeSession"}`)}
			if _, err := b.Handle(ctx, req, ""); err != nil || owner.closed.Load() != 0 {
				t.Fatalf("stale close affected the current runtime: %v", err)
			}
			req.RuntimeID = expected
			if _, err := b.Handle(ctx, req, ""); err != nil || owner.closed.Load() != 1 {
				t.Fatalf("matching close did not detach the runtime: %v", err)
			}
			attached, err := b.handleAttachSession(req, "")
			if err != nil || string(attached) != string(attachResult(nil, false, false)) {
				t.Fatalf("attach after close: %s, %v", attached, err)
			}
		})
	}
}
