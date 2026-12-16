package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// An inherited turn can be a previous owner's cancellation. Only its terminal
// event clears it; a reconnect, timeout, or an uncertain cancel cannot.
type stableDispatchGate struct {
	inherited      map[string]struct{}
	releasePending bool
	terminated     bool
}

func (g stableDispatchGate) afterPage(events []json.RawMessage) (stableDispatchGate, error) {
	next := stableDispatchGate{inherited: make(map[string]struct{}, len(g.inherited)), releasePending: g.releasePending, terminated: g.terminated}
	for id := range g.inherited {
		next.inherited[id] = struct{}{}
	}
	for _, raw := range events {
		outer, err := strictFields(raw, "event")
		if err != nil {
			return g, err
		}
		event, err := strictFields(outer["event"], "kind", "turnId")
		if err != nil {
			return g, err
		}
		switch jsonString(event["kind"]) {
		case "turnCompleted", "turnCancelled":
			id, err := wireuuid.Normalize(jsonString(event["turnId"]))
			if err != nil {
				return g, errors.New("invalid runtime terminal turn identity")
			}
			delete(next.inherited, id)
		case "terminated":
			next.terminated = true
			next.releasePending = false
			clear(next.inherited)
		}
	}
	return next, nil
}

func (g stableDispatchGate) releaseReady() bool {
	return g.releasePending && !g.terminated && len(g.inherited) == 0
}
