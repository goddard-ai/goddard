package storage

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentInventoryRequiresOriginalLeaseEvidence(t *testing.T) {
	const runtime = "10000000-0000-4000-8000-000000000001"
	const claim = "10000000-0000-4000-8000-000000000002"
	const grant = "10000000-0000-4000-8000-000000000003"
	row := StableLink{RuntimeSessionID: runtime, Generation: 1}
	agent := &runtimeipc.AgentIngressEvidence{Session: runtimeipc.SessionRef{SessionID: runtime, Generation: 1}, ClaimID: claim, GrantID: grant}
	owned, _ := json.Marshal(runtimeipc.ResourceClaim{ClaimID: claim, Session: agent.Session, Resources: []string{"agent-ingress", "cli-helper"}, Detail: json.RawMessage(`{"grantId":"` + grant + `","reservations":[]}`)})
	pending := []json.RawMessage{json.RawMessage(`"10000000-0000-4000-8000-000000000004"`)}
	claims := []json.RawMessage{owned}
	if !validAgentIngressInventory(row, pending, claims, agent) {
		t.Fatal("original lease rejected")
	}
	if validAgentIngressInventory(row, pending, claims, nil) {
		t.Fatal("unqualified ingress accepted")
	}
	if validAgentIngressInventory(row, pending, append(claims, owned), agent) {
		t.Fatal("extra claim accepted")
	}
	withReservation, _ := json.Marshal(runtimeipc.ResourceClaim{ClaimID: claim, Session: agent.Session, Detail: json.RawMessage(`{"grantId":"` + grant + `","reservations":["10000000-0000-4000-8000-000000000006"]}`)})
	if validAgentIngressInventory(row, pending, []json.RawMessage{withReservation}, agent) {
		t.Fatal("unanchored reservation accepted")
	}
	verified, err := runtimeipc.WithReconciledAgentReservations(*agent, []string{"10000000-0000-4000-8000-000000000006"})
	if err != nil || !validAgentIngressInventory(row, pending, []json.RawMessage{withReservation}, &verified) {
		t.Fatalf("reconciled reservation rejected: %v", err)
	}
	otherReservation, _ := json.Marshal(runtimeipc.ResourceClaim{ClaimID: claim, Session: agent.Session, Detail: json.RawMessage(`{"grantId":"` + grant + `","reservations":["10000000-0000-4000-8000-000000000007"]}`)})
	if validAgentIngressInventory(row, pending, []json.RawMessage{otherReservation}, &verified) {
		t.Fatal("different reservation accepted")
	}
	if _, err = runtimeipc.WithReconciledAgentReservations(*agent, []string{"10000000-0000-4000-8000-000000000006", "10000000-0000-4000-8000-000000000006"}); err == nil {
		t.Fatal("duplicate reservation evidence accepted")
	}
	foreign := *agent
	foreign.GrantID = "10000000-0000-4000-8000-000000000005"
	if validAgentIngressInventory(row, pending, claims, &foreign) {
		t.Fatal("different grant accepted")
	}
	if validAgentIngressInventory(row, append(pending, pending[0]), claims, agent) {
		t.Fatal("duplicate pending identity accepted")
	}
}
