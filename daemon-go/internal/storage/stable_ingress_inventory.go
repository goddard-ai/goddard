package storage

import (
	"bytes"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func stableInventoryAgentLaunch(raw json.RawMessage, row StableLink) (bool, error) {
	fields, err := strictFields(raw, "sessions")
	if err != nil {
		return false, err
	}
	var sessions []json.RawMessage
	if json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return false, errors.New("invalid runtime inventory")
	}
	for _, item := range sessions {
		entry, err := strictFields(item, "session", "launch")
		if err != nil {
			return false, err
		}
		session, err := strictFields(entry["session"], "sessionId", "generation")
		if err != nil {
			return false, err
		}
		id, err := wireuuid.Normalize(jsonString(session["sessionId"]))
		if err != nil {
			return false, err
		}
		if id != row.RuntimeSessionID {
			continue
		}
		var generation *uint64
		if json.Unmarshal(session["generation"], &generation) != nil || generation == nil || *generation != row.Generation {
			return false, errors.New("runtime generation changed")
		}
		launch, err := strictFields(entry["launch"], "agent")
		if err != nil {
			return false, err
		}
		agent := bytes.TrimSpace(launch["agent"])
		return len(agent) != 0 && !bytes.Equal(agent, []byte("null")), nil
	}
	return false, errors.New("runtime session is unavailable")
}

// An attached agent surface may account only for its own recorded claim.
// Unknown claims remain fenced; pending ingress IDs remain owned by the host
// and are handled through the receipt-backed service, not replayed here.
func validAgentIngressInventory(row StableLink, ingress, claims []json.RawMessage, agent *runtimeipc.AgentIngressEvidence) bool {
	if agent == nil {
		return len(ingress) == 0 && len(claims) == 0
	}
	if agent.Session != (runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}) || len(claims) != 1 {
		return false
	}
	var claim runtimeipc.ResourceClaim
	var detail struct {
		GrantID      string   `json:"grantId"`
		Reservations []string `json:"reservations"`
	}
	if json.Unmarshal(claims[0], &claim) != nil || claim.ClaimID != agent.ClaimID || claim.Session != agent.Session || json.Unmarshal(claim.Detail, &detail) != nil || detail.GrantID != agent.GrantID || !runtimeipc.MatchesAgentReservations(*agent, detail.Reservations) {
		return false
	}
	seen := make(map[string]bool, len(ingress))
	for _, raw := range ingress {
		var id string
		if json.Unmarshal(raw, &id) != nil {
			return false
		}
		id, err := wireuuid.Normalize(id)
		if err != nil || seen[id] {
			return false
		}
		seen[id] = true
	}
	return true
}
