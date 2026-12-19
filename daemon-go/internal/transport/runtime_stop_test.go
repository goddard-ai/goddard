package transport

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// Like HeldRuntime in waku-server, this backend holds the first operation
// while the real queue accepts requests and interrupts its bound runtime.
type heldRuntime struct {
	started                   chan struct{}
	release                   chan struct{}
	interrupts                atomic.Int32
	settleBefore, settleAfter bool
	// Only the session worker writes these. Tests inspect them after replies.
	retired          bool
	stopped, prompts []string
}

func (b *heldRuntime) Handle(ctx context.Context, req Request, _ string) (json.RawMessage, error) {
	var cmd struct{ Type, Prompt string }
	if err := json.Unmarshal(req.Command, &cmd); err != nil {
		return nil, err
	}
	if req.RuntimeID != "runtime" {
		return nil, errors.New("stale runtime")
	}
	c := CancellationFromContext(ctx)
	switch cmd.Type {
	case "cancel":
		if b.retired && !c.SignalledOperationSettled() {
			return nil, errors.New("stop lacks retirement receipt")
		}
		b.stopped = append(b.stopped, req.RequestID)
	case "rollback", "prompt":
		if err := c.BindRuntime(req.RuntimeID, func() { b.interrupts.Add(1) }); err != nil {
			return nil, err
		}
		if cmd.Type == "rollback" || cmd.Prompt == "preparing prompt" {
			if b.settleBefore {
				b.retired = true
				c.SettleOperation()
			}
			close(b.started)
			<-b.release
			if b.settleAfter {
				b.retired = true
				c.SettleOperation()
			}
		}
		if cmd.Type == "prompt" {
			if err := c.Deliver(func() error { b.prompts = append(b.prompts, cmd.Prompt); return nil }); err != nil {
				return nil, err
			}
		}
	default:
		return nil, errors.New("unexpected command")
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func checkRuntimeReply(t *testing.T, ch <-chan RuntimeResult, status string, executed bool) {
	t.Helper()
	timeout := time.After(5 * time.Second)
	select {
	case result, ok := <-ch:
		var outcome struct{ Status string }
		if !ok || result.Err != nil || !result.Dispatch.Respond || result.Dispatch.Executed != executed || json.Unmarshal(result.Dispatch.Outcome, &outcome) != nil || outcome.Status != status {
			t.Fatalf("expected %s executed=%v, received %+v", status, executed, result)
		}
		select {
		case _, more := <-ch:
			if more {
				t.Fatal("duplicate runtime reply")
			}
		case <-timeout:
			t.Fatal("runtime reply channel did not close")
		}
	case <-timeout:
		t.Fatal("missing runtime reply")
	}
}

type stopFixture struct {
	*heldRuntime
	q      *RuntimeQueues
	resume func()
}

func newStopFixture(t *testing.T) *stopFixture {
	t.Helper()
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &heldRuntime{started: make(chan struct{}), release: make(chan struct{})}
	resume := sync.OnceFunc(func() { close(b.release) })
	t.Cleanup(resume)
	q := NewRuntimeQueues(&Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: b})
	return &stopFixture{b, q, resume}
}

func (f *stopFixture) submit(t *testing.T, id, kind, prompt string) <-chan RuntimeResult {
	t.Helper()
	return f.submitAs(t, id, kind, prompt, "runtime", Admission{})
}

func (f *stopFixture) submitAs(t *testing.T, id, kind, prompt, runtime string, admission Admission) <-chan RuntimeResult {
	t.Helper()
	command, err := json.Marshal(map[string]string{"type": kind, "prompt": prompt})
	if err != nil {
		t.Fatal(err)
	}
	r := Request{RequestID: id, SessionID: "session", RuntimeID: runtime, Command: command}
	reply, err := f.q.Submit(context.Background(), r, admission, len(command))
	if err != nil {
		t.Fatal(err)
	}
	return reply
}

func (f *stopFixture) hold(t *testing.T, kind string) <-chan RuntimeResult {
	t.Helper()
	active := f.submit(t, "active", kind, "preparing prompt")
	select {
	case <-f.started:
	case <-time.After(5 * time.Second):
		t.Fatal("operation did not bind")
	}
	return active
}

func (f *stopFixture) checkStops(t *testing.T, signals int, ids ...string) {
	t.Helper()
	if !slices.Equal(f.stopped, ids) || int(f.interrupts.Load()) != signals {
		t.Fatalf("stops %v, interrupts %d, want %v and %d", f.stopped, f.interrupts.Load(), ids, signals)
	}
}

func TestRuntimeStopRetirementReceipt(t *testing.T) {
	for _, before := range []bool{false, true} {
		t.Run(fmt.Sprintf("settledBeforeStop=%v", before), func(t *testing.T) {
			f := newStopFixture(t)
			f.settleBefore, f.settleAfter = before, !before
			active := f.hold(t, "rollback")
			stop := f.submit(t, "stop", "cancel", "")
			if f.interrupts.Load() != 1 {
				t.Fatal("missing interrupt before release")
			}
			stale := f.submitAs(t, "stale", "cancel", "", "obsolete", Admission{})
			f.resume()
			checkRuntimeReply(t, active, "ok", true)
			checkRuntimeReply(t, stop, "ok", true)
			checkRuntimeReply(t, stale, "error", true)
			checkRuntimeReply(t, f.submit(t, "late", "cancel", ""), "error", true)
			checkRuntimeReply(t, f.submit(t, "stop", "cancel", ""), "ok", false)
			f.checkStops(t, 1, "stop")
		})
	}
}

func TestRuntimeStopBurstInterruptsHeldOperation(t *testing.T) {
	f := newStopFixture(t)
	active := f.hold(t, "rollback")
	var ids []string
	var replies []<-chan RuntimeResult
	began := time.Now()
	for i := 0; i < 30; i++ {
		id := fmt.Sprint(i)
		ids = append(ids, id)
		replies = append(replies, f.submit(t, id, "cancel", ""))
	}
	if f.interrupts.Load() != 30 || time.Since(began) > 250*time.Millisecond {
		t.Fatalf("got %d interrupts in %v", f.interrupts.Load(), time.Since(began))
	}
	f.resume()
	checkRuntimeReply(t, active, "ok", true)
	for _, reply := range replies {
		checkRuntimeReply(t, reply, "ok", true)
	}
	f.checkStops(t, 30, ids...)
}

func TestRuntimeStopRejectsStaleAndScoped(t *testing.T) {
	for _, tc := range []struct {
		id, runtime string
		admission   Admission
		executed    bool
	}{
		{"stale", "obsolete", Admission{}, true},
		{"scoped", "runtime", Admission{AgentTask: "agent"}, false},
	} {
		t.Run(tc.id, func(t *testing.T) {
			f := newStopFixture(t)
			active := f.hold(t, "rollback")
			stop := f.submitAs(t, tc.id, "cancel", "", tc.runtime, tc.admission)
			f.resume()
			checkRuntimeReply(t, active, "ok", true)
			checkRuntimeReply(t, stop, "error", tc.executed)
			f.checkStops(t, 0)
		})
	}
}

func TestRuntimeStopReplayLeavesLaterOperationAlone(t *testing.T) {
	f := newStopFixture(t)
	checkRuntimeReply(t, f.submit(t, "stop", "cancel", ""), "ok", true)
	f.checkStops(t, 0, "stop")
	active := f.hold(t, "rollback")
	replay := f.submit(t, "stop", "cancel", "")
	f.resume()
	checkRuntimeReply(t, active, "ok", true)
	checkRuntimeReply(t, replay, "ok", false)
	f.checkStops(t, 0, "stop")
}

func TestRuntimeStopDuringPromptPreparation(t *testing.T) {
	f := newStopFixture(t)
	active := f.hold(t, "prompt")
	stop := f.submit(t, "stop", "cancel", "")
	later := f.submit(t, "later", "prompt", "sent after Stop")
	f.resume()
	checkRuntimeReply(t, active, "error", true)
	checkRuntimeReply(t, stop, "ok", true)
	checkRuntimeReply(t, later, "ok", true)
	f.checkStops(t, 1, "stop")
	if !slices.Equal(f.prompts, []string{"sent after Stop"}) {
		t.Fatalf("delivered: %v", f.prompts)
	}
}

func TestRuntimeStopPreservesQueuedPromptOrder(t *testing.T) {
	f := newStopFixture(t)
	active := f.hold(t, "rollback")
	earlier := f.submit(t, "earlier", "prompt", "earlier accepted prompt")
	stop := f.submit(t, "stop", "cancel", "")
	later := f.submit(t, "later", "prompt", "later prompt")
	f.resume()
	for _, reply := range []<-chan RuntimeResult{active, earlier, stop, later} {
		checkRuntimeReply(t, reply, "ok", true)
	}
	f.checkStops(t, 1, "stop")
	if !slices.Equal(f.prompts, []string{"earlier accepted prompt", "later prompt"}) {
		t.Fatalf("delivered: %v", f.prompts)
	}
}

func TestRuntimeStopUnderPromptLoad(t *testing.T) {
	f := newStopFixture(t)
	active := f.hold(t, "rollback")
	body := strings.Repeat("a", 64*1024)
	var replies []<-chan RuntimeResult
	var accepted []string
	for i := 0; i < 512; i++ {
		text := fmt.Sprintf("%d:%s", i, body)
		cmd, err := json.Marshal(map[string]string{"type": "prompt", "prompt": text})
		if err != nil {
			t.Fatal(err)
		}
		req := Request{RequestID: fmt.Sprint(i), SessionID: "session", RuntimeID: "runtime", Command: cmd}
		result, err := f.q.Submit(context.Background(), req, Admission{}, len(cmd))
		if i >= 256 {
			if !errors.Is(err, ErrRuntimeQueueFull) || result != nil {
				t.Fatalf("expected overload at %d, got %v", i, err)
			}
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		replies = append(replies, result)
		accepted = append(accepted, text)
	}
	start := time.Now()
	stop := f.submit(t, "stop", "cancel", "")
	if f.interrupts.Load() != 1 || time.Since(start) > 250*time.Millisecond {
		t.Fatal("stop blocked by full queue")
	}
	f.resume()
	checkRuntimeReply(t, active, "ok", true)
	for _, reply := range replies {
		checkRuntimeReply(t, reply, "ok", true)
	}
	checkRuntimeReply(t, stop, "ok", true)
	f.checkStops(t, 1, "stop")
	if !slices.Equal(f.prompts, accepted) {
		t.Fatal("delivered prompts differ from accepted sequence")
	}
	checkRuntimeReply(t, f.submit(t, "after", "prompt", "after recovery"), "ok", true)
	if !slices.Equal(f.prompts, append(accepted, "after recovery")) {
		t.Fatal("queue failed to recover")
	}
}
