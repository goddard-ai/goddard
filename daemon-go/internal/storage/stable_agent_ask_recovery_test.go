package storage

import (
	"encoding/json"
	"testing"
)

func TestPendingIngressInventorySkipsAmbiguousIdentities(t *testing.T) {
	const instance = "10000000-0000-4000-8000-000000000001"
	const first = "10000000-0000-4000-8000-000000000002"
	const second = "10000000-0000-4000-8000-000000000003"
	const duplicate = "10000000-0000-4000-8000-000000000004"
	const unique = "10000000-0000-4000-8000-000000000005"
	raw := json.RawMessage(`{"runtimeInstance":"` + instance + `","epoch":3,"sessions":[{"session":{"sessionId":"` + first + `","generation":1},"pendingIngress":["` + duplicate + `","` + unique + `"]},{"session":{"sessionId":"` + second + `","generation":1},"pendingIngress":["` + duplicate + `"]}]}`)
	got, err := pendingIngressInventory(raw, 3, instance)
	if err != nil || len(got) != 1 || got[0].id != unique || got[0].session.SessionID != first {
		t.Fatalf("inventory = %+v, %v", got, err)
	}
	if _, err := pendingIngressInventory(raw, 4, instance); err == nil {
		t.Fatal("stale inventory accepted")
	}
	if _, err := pendingIngressInventory(raw, 3, second); err == nil {
		t.Fatal("foreign host inventory accepted")
	}
}
