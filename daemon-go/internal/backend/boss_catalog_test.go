package backend

import "testing"

func TestBossCatalogManagedSessionsAndTicketSelection(t *testing.T) {
	view, err := decodeBossCatalog([]byte(`{
		"identity":{"id":"10000000-0000-4000-8000-000000000001"},
		"sessionId":"20000000-0000-4000-8000-000000000001",
		"employees":[
			{"sessionId":"20000000-0000-4000-8000-000000000002","state":"queued","ticket":{"provider":"codex","model":"fixture","reasoningEffort":"high"}},
			{"sessionId":"20000000-0000-4000-8000-000000000003","expired":true}
		],
		"retiredEmployees":[{"sessionId":"20000000-0000-4000-8000-000000000004"}],
		"planning":[{"sessionId":"20000000-0000-4000-8000-000000000005"}]
	}`))
	if err != nil {
		t.Fatal(err)
	}
	if view.ProjectID != "10000000-0000-4000-8000-000000000001" || len(view.ManagedIDs) != 5 || len(view.Employees) != 2 {
		t.Fatalf("unexpected catalog: %+v", view)
	}
	queued := view.Employees["20000000-0000-4000-8000-000000000002"]
	if queued.Lifecycle != "queued" || queued.Ticket == nil || queued.Ticket.Provider != "codex" || queued.Ticket.Model != "fixture" || queued.Ticket.ReasoningEffort == nil || *queued.Ticket.ReasoningEffort != "high" {
		t.Fatalf("queued selection: %+v", queued)
	}
	if expired := view.Employees["20000000-0000-4000-8000-000000000003"]; expired.Lifecycle != "expired" {
		t.Fatalf("legacy lifecycle: %+v", expired)
	}
}
