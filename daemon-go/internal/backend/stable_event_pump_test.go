package backend

import (
	"context"
	"io"
	"testing"
)

func TestRuntimePumpReportsFailuresUntilRetirementCommits(t *testing.T) {
	route := &stableStopRoute{}
	ctx, cancel := context.WithCancel(context.Background())
	pump := &runtimeEventPump{cancel: cancel}
	route.pump = pump
	route.recoveryReady = true
	route.mu.Lock()
	started := make(chan struct{})
	done := make(chan RuntimePumpExit, 1)
	go func() { close(started); done <- finishRuntimePump(route, pump, ctx, RuntimePumpExit{Err: io.EOF}) }()
	<-started
	// The retirement gate remains held while the stream can close. A successful
	// retirement cancels before releasing it, so that closure is not fatal.
	cancel()
	route.mu.Unlock()
	if got := <-done; got.Err != nil {
		t.Fatalf("retired pump reported %v", got.Err)
	}
	if route.pump != nil || route.recoveryReady {
		t.Fatal("retired pump still permits recovery")
	}
	freshCtx, freshCancel := context.WithCancel(context.Background())
	defer freshCancel()
	fresh := &runtimeEventPump{cancel: freshCancel}
	route.pump = fresh
	if got := finishRuntimePump(route, fresh, freshCtx, RuntimePumpExit{Err: io.EOF}); got.Err != io.EOF {
		t.Fatalf("live pump failure lost: %v", got.Err)
	}
}

type unresolvedRecoveryOwner struct{ stopFixture }

func (*unresolvedRecoveryOwner) RecoveryControlsReady() bool { return false }

func TestRuntimeRecoveryRejectsUnsettledControlState(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	route := &stableStopRoute{owner: &unresolvedRecoveryOwner{}, recoveryReady: true, pump: &runtimeEventPump{ctx: ctx}}
	if route.canRecover() {
		t.Fatal("unsettled controls allowed recovery")
	}
	route.owner = &stopFixture{}
	if !route.canRecover() {
		t.Fatal("settled controls did not allow recovery")
	}
}
