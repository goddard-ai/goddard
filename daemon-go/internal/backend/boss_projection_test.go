package backend

import (
	"context"
	"encoding/json"
	"errors"
	"testing"
)

func TestBossProjectionUsesQueuedTicketOnly(t *testing.T) {
	original := map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "model": json.RawMessage(`"old"`), "reasoning_effort": json.RawMessage(`"high"`)}
	for _, lifecycle := range []string{"queued", "dispatching", "working", "finishing", "expired"} {
		t.Run(lifecycle, func(t *testing.T) {
			lookup := func(_ context.Context, id string) (*EmployeeSelection, error) {
				if id != fixtureID {
					t.Fatal("wrong employee ID")
				}
				return &EmployeeSelection{Lifecycle: lifecycle, Ticket: &SelectionTicket{Provider: "claude", Model: "selected"}}, nil
			}
			result, err := BossProjection(lookup)(context.Background(), fixtureID, original)
			if err != nil {
				t.Fatal(err)
			}
			if lifecycle == "queued" || lifecycle == "dispatching" {
				if string(result["provider"]) != `"claude"` || string(result["model"]) != `"selected"` || result["reasoning_effort"] != nil {
					t.Fatalf("projection %+v", result)
				}
			} else if string(result["provider"]) != `"codex"` || string(result["reasoning_effort"]) != `"high"` {
				t.Fatalf("unexpected projection %+v", result)
			}
			if string(original["provider"]) != `"codex"` || string(original["reasoning_effort"]) != `"high"` {
				t.Fatal("mutated session")
			}
		})
	}
	withoutTicket := BossProjection(func(context.Context, string) (*EmployeeSelection, error) {
		return &EmployeeSelection{Lifecycle: "queued"}, nil
	})
	unchanged, err := withoutTicket(context.Background(), fixtureID, original)
	if err != nil || string(unchanged["provider"]) != `"codex"` {
		t.Fatalf("missing ticket %+v %v", unchanged, err)
	}
	effort := "low"
	project := BossProjection(func(context.Context, string) (*EmployeeSelection, error) {
		return &EmployeeSelection{Lifecycle: "queued", Ticket: &SelectionTicket{Provider: "codex", Model: "new", ReasoningEffort: &effort}}, nil
	})
	result, err := project(context.Background(), fixtureID, original)
	if err != nil || string(result["reasoning_effort"]) != `"low"` {
		t.Fatalf("effort %+v %v", result, err)
	}
	for _, lookup := range []EmployeeLookup{nil, func(context.Context, string) (*EmployeeSelection, error) { return nil, errors.New("lookup failed") }, func(context.Context, string) (*EmployeeSelection, error) {
		return &EmployeeSelection{Lifecycle: "future"}, nil
	}} {
		if _, err := BossProjection(lookup)(context.Background(), fixtureID, original); err == nil {
			t.Fatal("missing or invalid Boss state accepted")
		}
	}
}
