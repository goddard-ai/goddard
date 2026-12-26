package backend

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCheckpointAdmissionSharesCanonicalLaneAndKeepsOtherWorktreesMoving(t *testing.T) {
	a := &workspaceCheckpointAdmission{}
	worktree := t.TempDir()
	alias := filepath.Join(t.TempDir(), "alias")
	if err := os.Symlink(worktree, alias); err != nil {
		t.Fatal(err)
	}
	root, release, err := a.acquire(t.Context(), worktree, false, 128)
	if err != nil {
		t.Fatal(err)
	}
	defer release()

	wait, cancel := context.WithTimeout(t.Context(), 150*time.Millisecond)
	defer cancel()
	blocked := make(chan error, 1)
	go func() {
		_, release, err := a.acquire(wait, alias, true, 128)
		if release != nil {
			release()
		}
		blocked <- err
	}()
	otherCtx, stopOther := context.WithTimeout(t.Context(), time.Second)
	defer stopOther()
	other, releaseOther, err := a.acquire(otherCtx, t.TempDir(), true, 128)
	if err != nil {
		t.Fatalf("separate checkout blocked: %v", err)
	}
	defer releaseOther()
	if other == root {
		t.Fatal("two unrelated checkouts resolved to one lane")
	}
	if err := <-blocked; !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("alias acquired an active checkout: %v", err)
	}

	a.mu.Lock()
	users := a.lanes[root].users
	a.mu.Unlock()
	if users != 1 {
		t.Fatalf("canceled waiter leaked its lane claim: %d users", users)
	}
}

func TestCheckpointAdmissionReleasesByteBudget(t *testing.T) {
	a := &workspaceCheckpointAdmission{}
	worktree := t.TempDir()
	_, release, err := a.acquire(t.Context(), worktree, true, transport.MaxWireMessageBytes)
	if err != nil {
		t.Fatal(err)
	}
	other := t.TempDir()
	_, unexpected, rejected := a.acquire(t.Context(), other, true, 1)
	if unexpected != nil {
		unexpected()
	}
	release()
	if rejected == nil {
		t.Fatal("accepted an end capture over the admission byte budget")
	}
	_, release, err = a.acquire(t.Context(), other, true, 1)
	if err != nil {
		t.Fatalf("byte reservation was not released: %v", err)
	}
	release()
}
