package backend

import (
	"encoding/json"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestManagedGoalClaimMatchesRust(t *testing.T) {
	goClient, rustClient := worktreeOracleClientsWithBackend(t, &StableRuntimeBackend{})
	request := nativeRequester(t)
	for i, claim := range [][2]string{{fixtureID, fixtureID}, {fixtureID, fixtureID}, {fixtureID, fixtureProject}, {fixtureID, fixtureID}, {fixtureProject, fixtureID}} {
		cmd := map[string]any{"type": "claimManagedGoalTurn", "goalId": claim[0], "turnId": claim[1]}
		got, want := request(goClient, 4100+i, cmd), request(rustClient, 4100+i, cmd)
		if got["type"] != "managedGoalTurnClaimed" || got["claimed"] != want["claimed"] || got["claimed"] != (i != 1 && i != 3) {
			t.Fatalf("claim %d Go=%v Rust=%v", i, got, want)
		}
	}
}

func TestManagedGoalConcurrentClaims(t *testing.T) {
	b := &StableRuntimeBackend{}
	raw, _ := json.Marshal(map[string]any{"type": "claimManagedGoalTurn", "goalId": fixtureProject, "turnId": fixtureID})
	req := transport.Request{SessionID: fixtureID, Command: raw}
	if _, err := b.Handle(t.Context(), req, fixtureID); err == nil {
		t.Fatal("agent claim succeeded")
	}
	var wg sync.WaitGroup
	var winners atomic.Int32
	for range 32 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			data, err := b.Handle(t.Context(), req, "")
			var out struct{ Payload struct{ Claimed bool } }
			if err != nil || json.Unmarshal(data, &out) != nil {
				t.Errorf("claim: %s %v", data, err)
				return
			}
			if out.Payload.Claimed {
				winners.Add(1)
			}
		}()
	}
	wg.Wait()
	if winners.Load() != 1 {
		t.Fatalf("got %d winners", winners.Load())
	}
}
