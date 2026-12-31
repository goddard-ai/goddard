//go:build darwin || linux

package startup

import (
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestPlanningSupervisorAdmission(t *testing.T) {
	ctx := t.Context()
	state, err := OpenState(ctx, t.TempDir(), nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer state.Close()
	gate, err := boss.NewPromptAuthorityGate(state.Owner)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &backend.StableRuntimeBackend{Hub: hub, Sessions: state.Live}
	p := boss.PlanRequest{Title: "Design", PlanFile: "design.md", Prompt: "Plan a feature"}
	if err = p.Prepare(state.Owner.Root()); err != nil {
		t.Fatal(err)
	}
	if _, _, err = createBossSession(ctx, state.DB, state.Owner, runtime, gate, *p.Provider, p.Model, "ask", "", "", &p, nil); err == nil || err.Error() != "planning session is unavailable" {
		t.Fatal(err)
	}
	raw, _, err := boss.ReadSnapshot(ctx, state.DB)
	var roster boss.CoordinatorRoster
	if err != nil || json.Unmarshal(raw, &roster) != nil || len(roster.Planning) != 1 {
		t.Fatal("missing planner", err)
	}
	planner := roster.Planning[0].SessionID
	projects, _ := runtime.Sessions.CatalogSnapshot()
	summon := BossSummon(state.DB, runtime, gate, nil, func() {}, func(s string) (string, error) { return s, nil })
	provider, model, purpose := "codex", "fixture", "helping"
	req := backend.BossSummonRequest{Provider: &provider, Model: &model, Purpose: &purpose, Project: projects[0].Path, JobTitle: "Research", WorkGoal: "assistant", Prompt: "Check the design"}
	if _, err = summon.Submit(ctx, planner, req); err == nil || !strings.Contains(err.Error(), "only Boss") {
		t.Fatalf("planner summoned assistant: %v", err)
	}
	req.WorkGoal = "actor"
	req.NewOutcome = json.RawMessage(`{"outcome":"Design reviewed"}`)
	if _, err = summon.Submit(ctx, "20000000-0000-4000-8000-000000000001", req); err == nil {
		t.Fatal("unregistered planner admitted")
	}
	req.Plan = &p.PlanFile
	if _, err = summon.Submit(ctx, planner, req); err == nil || !strings.Contains(err.Error(), "unapproved") {
		t.Fatalf("draft implementation admitted: %v", err)
	}
	research := "research"
	req.AssignmentKind = &research
	result, err := summon.Submit(ctx, planner, req)
	if err != nil {
		t.Fatal(err)
	}
	raw, _, err = boss.ReadSnapshot(ctx, state.DB)
	var saved struct {
		Employees []struct {
			SessionID, SupervisorID, PlanID string
			PlanBinding                     *boss.PlanBinding
		}
	}
	if err != nil || json.Unmarshal(raw, &saved) != nil || len(saved.Employees) != 1 || saved.Employees[0].SupervisorID != planner || saved.Employees[0].SessionID != result.SessionID {
		t.Fatal("wrong supervisor", err)
	}
	employee := saved.Employees[0]
	if employee.PlanBinding == nil || employee.PlanID == "" || employee.PlanBinding.PlanID != employee.PlanID || employee.PlanBinding.RevisionID != "" {
		t.Fatal("invalid draft research binding")
	}
}
