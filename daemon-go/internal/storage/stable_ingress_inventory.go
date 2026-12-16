package storage

import (
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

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
	if json.Unmarshal(claims[0], &claim) != nil || claim.ClaimID != agent.ClaimID || claim.Session != agent.Session || json.Unmarshal(claim.Detail, &detail) != nil || detail.GrantID != agent.GrantID || detail.Reservations == nil || len(detail.Reservations) != 0 {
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
