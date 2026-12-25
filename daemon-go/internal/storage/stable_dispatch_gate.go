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
	cancelling     map[string]struct{}
	active         string
	releasePending bool
	terminated     bool
}

func (g stableDispatchGate) afterPage(events []json.RawMessage, ignored ...map[string]bool) (stableDispatchGate, error) {
	next := stableDispatchGate{inherited: make(map[string]struct{}, len(g.inherited)), cancelling: make(map[string]struct{}, len(g.cancelling)), active: g.active, releasePending: g.releasePending, terminated: g.terminated}
	settled := make(map[string]bool)
	if len(ignored) > 0 {
		for id := range ignored[0] {
			settled[id] = true
		}
	}
	for id := range g.inherited {
		next.inherited[id] = struct{}{}
	}
	for id := range g.cancelling {
		next.cancelling[id] = struct{}{}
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
		case "turnStarted":
			id, err := wireuuid.Normalize(jsonString(event["turnId"]))
			if err != nil {
				return g, errors.New("invalid runtime started turn identity")
			}
			if !settled[id] {
				next.active = id
			}
		case "turnCompleted", "turnCancelled":
			id, err := wireuuid.Normalize(jsonString(event["turnId"]))
			if err != nil {
				return g, errors.New("invalid runtime terminal turn identity")
			}
			settled[id] = true
			delete(next.inherited, id)
			delete(next.cancelling, id)
			if next.active == id {
				next.active = ""
			}
		case "terminated":
			next.active = ""
			next.terminated = true
			next.releasePending = false
			clear(next.inherited)
			clear(next.cancelling)
		}
	}
	return next, nil
}

func (g stableDispatchGate) releaseReady() bool {
	return g.releasePending && !g.terminated && len(g.inherited) == 0 && len(g.cancelling) == 0
}
