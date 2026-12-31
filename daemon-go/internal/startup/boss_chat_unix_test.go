//go:build darwin || linux

package startup

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCreateBossChatReplacesMissingTask(t *testing.T) {
	ctx := context.Background()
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
	raw, err := freshBossRoster()
	if err != nil {
		t.Fatal(err)
	}
	var roster map[string]json.RawMessage
	if err := json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	const missingID = "00000000-0000-4000-8000-000000000010"
	roster["sessionId"], _ = json.Marshal(missingID)
	raw, _ = json.Marshal(roster)
	if _, err := boss.SaveSnapshot(ctx, state.DB, nil, raw); err != nil {
		t.Fatal(err)
	}
	if _, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", missingID); err != nil {
		t.Fatal(err)
	}
	after, revision, err := boss.ReadSnapshot(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	var saved struct {
		SessionID string
		Identity  struct{ ID string }
		Personas  []json.RawMessage
	}
	if err := json.Unmarshal(after, &saved); err != nil {
		t.Fatal(err)
	}
	if saved.SessionID == "" || saved.SessionID == missingID || len(saved.Personas) != 6 {
		t.Fatalf("unexpected replacement roster: chat=%s, personas=%d", saved.SessionID, len(saved.Personas))
	}
	session, err := state.Live.Get(saved.SessionID)
	if err != nil || session == nil {
		t.Fatalf("replacement chat was not published: %v", err)
	}
	if _, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", saved.SessionID); err == nil {
		t.Fatal("an existing Boss chat was replaced")
	}
	if _, current, err := boss.ReadSnapshot(ctx, state.DB); err != nil || current != revision {
		t.Fatalf("attempt to replace an existing chat changed revision: %d, %v", current, err)
	}
	const drift = "00000000-0000-4000-8000-000000000011"
	if _, err := state.DB.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, drift, "Other", t.TempDir(), 1, 1); err != nil {
		t.Fatal(err)
	}
	current, columns, err := state.Live.BeginSessionUpdate(ctx, saved.SessionID)
	if err != nil {
		t.Fatal(err)
	}
	candidate := make(map[string]json.RawMessage, len(current))
	for key, value := range current {
		candidate[key] = value
	}
	candidate["project_id"], _ = json.Marshal(drift)
	columns.ProjectID = drift
	workspace := `{"kind":"worktree","path":"/other/worktree","name":"other"}`
	columns.Workspace = &workspace
	candidate["workspace"] = json.RawMessage(workspace)
	if err := state.Live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: current, Candidate: candidate, Columns: columns}}); err != nil {
		t.Fatal(err)
	}
	if _, err := state.DB.ExecContext(ctx, `DELETE FROM projects WHERE id=?`, saved.Identity.ID); err != nil {
		t.Fatal(err)
	}
	state.Live.ReplaceProjects([]storage.Project{{ID: drift}})
	if _, _, err := repairBossChat(ctx, state.DB, state.Owner, runtime, gate, saved.SessionID, saved.Identity.ID); err != nil {
		t.Fatal(err)
	}
	reloaded, err := storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := reloaded.CatalogSnapshot()
	foundProject := false
	for _, project := range projects {
		foundProject = foundProject || (project.ID == saved.Identity.ID && project.Name == "Boss")
	}
	if !foundProject {
		t.Fatal("Boss project was not recreated")
	}
	repaired, err := reloaded.Hydrate(ctx, saved.SessionID)
	if err != nil || string(repaired["project_id"]) != `"`+saved.Identity.ID+`"` || string(repaired["workspace"]) == workspace {
		t.Fatalf("workspace repair did not persist the Boss project: %s, %v", repaired["project_id"], err)
	}

	current, columns, err = state.Live.BeginSessionUpdate(ctx, saved.SessionID)
	if err != nil {
		t.Fatal(err)
	}
	candidate = make(map[string]json.RawMessage, len(current))
	for key, value := range current {
		candidate[key] = value
	}
	archived := uint64(2)
	columns.ArchivedAt = &archived
	candidate["archived_at"] = json.RawMessage(`2`)
	if err := state.Live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: current, Candidate: candidate, Columns: columns}}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := repairBossChat(ctx, state.DB, state.Owner, runtime, gate, saved.SessionID, saved.Identity.ID); err != nil {
		t.Fatal(err)
	}
	reloaded, err = storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	_, recovered, err := reloaded.BeginSessionUpdate(ctx, saved.SessionID)
	if err != nil || recovered.ArchivedAt != nil || recovered.UpdatedAt < columns.UpdatedAt {
		t.Fatalf("archived Boss chat was not recovered: %+v, %v", recovered, err)
	}

}

func TestCreateBossPlanPreservesSeedOnLaunchFailure(t *testing.T) {
	ctx := context.Background()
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
	create := func(file string) error {
		p := boss.PlanRequest{Title: " Draft ", Prompt: " Plan my change ", PlanFile: file}
		if err := p.Prepare(state.Owner.Root()); err != nil {
			return err
		}
		_, _, err := createBossSession(ctx, state.DB, state.Owner, runtime, gate, *p.Provider, p.Model, "autoAcceptEdits", "", "", &p, nil)
		return err
	}
	if err := create("../outside.md"); err == nil {
		t.Fatal("accepted traversal")
	}
	if err := create("draft.md"); err == nil || err.Error() != "planning session is unavailable" {
		t.Fatalf("unexpected launch outcome %v", err)
	}
	raw, rev, err := boss.ReadSnapshot(ctx, state.DB)
	var roster boss.CoordinatorRoster
	if err != nil || json.Unmarshal(raw, &roster) != nil || len(roster.Planning) != 1 || roster.SessionID != "" {
		t.Fatalf("missing standalone plan %v", err)
	}
	task := roster.Planning[0].SessionID
	row, cols, err := state.Live.BeginSessionUpdate(ctx, task)
	if err != nil || cols.Model == nil || *cols.Model != "gpt-6.1-sol" || cols.ReasoningEffort == nil || *cols.ReasoningEffort != "medium" || cols.Title != "Draft" {
		t.Fatalf("wrong saved defaults %v", err)
	}
	var messages []struct{ Content, Role string }
	if json.Unmarshal(row["messages"], &messages) != nil || len(messages) != 1 || messages[0].Role != "user" || !strings.HasPrefix(messages[0].Content, "Plan my change\n\n") || !strings.Contains(messages[0].Content, "plans/draft.md") {
		t.Fatal("missing planning seed")
	}
	if err = create("workspace/plans/draft.md"); err == nil || !strings.Contains(err.Error(), "already exists") {
		t.Fatalf("duplicate result %v", err)
	}
	if _, next, err := boss.ReadSnapshot(ctx, state.DB); err != nil || rev != next {
		t.Fatalf("duplicate changed roster: %v", err)
	}
	var count int
	if err = state.DB.QueryRow("SELECT count(*) FROM sessions").Scan(&count); err != nil || count != 1 {
		t.Fatalf("sessions=%d %v", count, err)
	}
}

func TestBossPlanApprovalIsAtomic(t *testing.T) {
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
	if _, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", ""); err != nil {
		t.Fatal(err)
	}
	p := boss.PlanRequest{Title: "Draft", PlanFile: "draft.md", Prompt: "Write a plan"}
	if err = p.Prepare(state.Owner.Root()); err != nil {
		t.Fatal(err)
	}
	if _, _, err = createBossSession(ctx, state.DB, state.Owner, runtime, gate, *p.Provider, p.Model, "ask", "", "", &p, nil); err == nil || err.Error() != "planning session is unavailable" {
		t.Fatal(err)
	}
	if _, err = gate.FileOperation(ctx, state.DB, "", "writeFile", p.PlanFile, "exact bytes", nil); err != nil {
		t.Fatal(err)
	}
	preview, err := gate.FileOperation(ctx, state.DB, "", "previewPlan", p.PlanFile, "", nil)
	if err != nil {
		t.Fatal(err)
	}
	reviewed, err := json.Marshal(preview.(map[string]any)["reviewed"])
	if err != nil {
		t.Fatal(err)
	}
	op := map[string]json.RawMessage{"planFile": json.RawMessage(`"draft.md"`), "reviewed": reviewed}
	before, rev, err := boss.ReadSnapshot(ctx, state.DB)
	var roster boss.CoordinatorRoster
	if err != nil || json.Unmarshal(before, &roster) != nil || len(roster.Planning) != 1 {
		t.Fatal(err)
	}
	if _, err = state.DB.Exec(`CREATE TRIGGER reject_approval BEFORE INSERT ON boss_payloads BEGIN SELECT RAISE(ABORT,'approval failed'); END`); err != nil {
		t.Fatal(err)
	}
	if _, _, err = gate.FinalizePlan(ctx, state.DB, state.Live, op); err == nil || !strings.Contains(err.Error(), "approval failed") {
		t.Fatalf("approval rollback: %v", err)
	}
	if _, next, err := boss.ReadSnapshot(ctx, state.DB); err != nil || rev != next {
		t.Fatalf("rollback changed roster: %v", err)
	}
	check := func(want bool) {
		t.Helper()
		reloaded, err := storage.LoadLiveSessions(ctx, state.DB)
		if err != nil {
			t.Fatal(err)
		}
		for _, live := range []*storage.LiveSessions{state.Live, reloaded} {
			chat, err := live.Hydrate(ctx, roster.SessionID)
			if err != nil {
				t.Fatal(err)
			}
			queue := string(chat["queued_messages"])
			if (strings.Count(queue, "planFinalized") == 1 && strings.Contains(queue, `"hidden":true`)) != want {
				t.Fatalf("handoff want=%v: %s", want, queue)
			}
			plan, err := live.Hydrate(ctx, roster.Planning[0].SessionID)
			if err != nil || strings.Contains(string(plan["planning"]), "finalizedAt") != want {
				t.Fatalf("approval marker want=%v: %s %v", want, plan["planning"], err)
			}
		}
	}
	check(false)
	if _, err = state.DB.Exec("DROP TRIGGER reject_approval"); err != nil {
		t.Fatal(err)
	}
	if _, target, err := gate.FinalizePlan(ctx, state.DB, state.Live, op); err != nil || target != roster.SessionID {
		t.Fatalf("handoff target %s %v", target, err)
	}
	if _, _, err := gate.FinalizePlan(ctx, state.DB, state.Live, op); err == nil {
		t.Fatal("approved twice")
	}
	check(true)
	raw, _, err := boss.ReadSnapshot(ctx, state.DB)
	if err != nil || json.Unmarshal(raw, &roster) != nil || roster.Planning[0].FinalizedAt == nil {
		t.Fatal("missing approved plan", err)
	}
	task := roster.Planning[0].SessionID
	at := *roster.Planning[0].FinalizedAt
	runtime.Sessions, err = storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	var retired []string
	runtime.RetireTerminals = func(ids []string, _ string) { retired = append(retired, ids...) }
	for _, delta := range []uint64{3599, 3600, 3601} {
		if err = archiveGracedPlans(ctx, state.DB, runtime, gate, roster, at+delta); err != nil {
			t.Fatal(err)
		}
		_, cols, err := runtime.Sessions.BeginColdSessionUpdate(ctx, task)
		if err != nil || (cols.ArchivedAt != nil) != (delta >= 3600) {
			t.Fatalf("archive at +%d: %v %v", delta, cols.ArchivedAt, err)
		}
	}
	if len(retired) != 1 || retired[0] != task {
		t.Fatalf("retired %v", retired)
	}
	var saved uint64
	if err = state.DB.QueryRow("SELECT archived_at FROM sessions WHERE id=?", task).Scan(&saved); err != nil || saved != at+3600 {
		t.Fatalf("saved grace archive %d: %v", saved, err)
	}
}

func TestEmployeeInputWaitsForAuthorityWithoutHoldingLifecycle(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	state, err := OpenState(ctx, t.TempDir(), nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer state.Close()
	gate, err := boss.NewPromptAuthorityGate(state.Owner)
	if err != nil {
		t.Fatal(err)
	}
	releaseGate, err := gate.TryMutation()
	if err != nil {
		t.Fatal(err)
	}
	defer releaseGate()
	runtime := new(backend.StableRuntimeBackend)
	const id = "21000000-0000-4000-8000-000000000091"
	short, stop := context.WithTimeout(ctx, 25*time.Millisecond)
	defer stop()
	if _, _, err := acquireEmployeeInput(short, runtime, gate, id); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		lease, release, err := acquireEmployeeInput(ctx, runtime, gate, id)
		if err == nil {
			lease.Close()
			release()
		}
		done <- err
	}()
	select {
	case err := <-done:
		t.Fatal("early return", err)
	case <-time.After(25 * time.Millisecond):
	}
	release, err := runtime.LockBossTaskLifecycles(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	releaseGate()
	release()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestCounselChatLifecycle(t *testing.T) {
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
	open := func(provider string) (any, any, error) {
		return openCounselChat(ctx, state.DB, state.Owner, runtime, gate, provider, nil, "ask")
	}
	if _, err = state.DB.ExecContext(ctx, `CREATE TRIGGER reject_counsel BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, _, err = open("codex"); err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("fault injection: %v", err)
	}
	if raw, _, err := boss.ReadSnapshot(ctx, state.DB); err != nil || len(raw) != 0 {
		t.Fatalf("orphaned Counsel state: %v %d", err, len(raw))
	}
	if _, err = state.DB.ExecContext(ctx, "DROP TRIGGER reject_counsel"); err != nil {
		t.Fatal(err)
	}
	var task string
	check := func(provider string, revision int) {
		t.Helper()
		result, project, err := open(provider)
		if err != nil {
			t.Fatal(err)
		}
		row := result.(map[string]json.RawMessage)
		var id string
		if json.Unmarshal(row["id"], &id) != nil || id == "" || string(row["title"]) != `"Counsel"` || string(row["provider"]) != `"codex"` || string(row["boss_managed"]) != "true" || string(row["agent_rename_allowed"]) == "true" || len(row["archived_at"]) > 0 {
			t.Fatalf("invalid chat %s %s %s", id, row["provider"], row["archived_at"])
		}
		if task != "" && task != id {
			t.Fatal("Counsel replaced on reopen")
		}
		task = id
		raw, _, err := boss.ReadSnapshot(ctx, state.DB)
		if err != nil {
			t.Fatal(err)
		}
		var doc struct {
			SessionID string
			Identity  boss.EmployeeIdentity
			Counsel   struct {
				SessionID string
				Identity  boss.EmployeeIdentity
				Revision  int
			}
		}
		if err = json.Unmarshal(raw, &doc); err != nil || doc.SessionID != "" || doc.Counsel.SessionID != task || doc.Identity.ID != project.(storage.Project).ID || doc.Counsel.Identity.ID == "" || doc.Counsel.Identity.Name == doc.Identity.Name || doc.Counsel.Revision != revision {
			t.Fatalf("roster: %+v %v", doc, err)
		}
	}
	check("codex", 1)
	check("claude", 1)
	current, columns, err := state.Live.BeginSessionUpdate(ctx, task)
	if err != nil {
		t.Fatal(err)
	}
	candidate := make(map[string]json.RawMessage)
	for key, value := range current {
		candidate[key] = value
	}
	archived := columns.UpdatedAt
	columns.ArchivedAt = &archived
	candidate["archived_at"], _ = json.Marshal(archived)
	if err = state.Live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: current, Candidate: candidate, Columns: columns}}); err != nil {
		t.Fatal(err)
	}
	runtime.Sessions, err = storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	check("claude", 2)
	check("claude", 2)
}

func TestCounselDecisionTransaction(t *testing.T) {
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
	session, _, err := openCounselChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask")
	if err != nil {
		t.Fatal(err)
	}
	var advisor, source string
	if err = json.Unmarshal(session.(map[string]json.RawMessage)["id"], &advisor); err != nil {
		t.Fatal(err)
	}
	coordinator, _, err := createBossChat(ctx, state.DB, state.Owner, runtime, gate, "codex", nil, "ask", "")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(coordinator.(map[string]json.RawMessage)["id"], &source); err != nil {
		t.Fatal(err)
	}
	var op map[string]json.RawMessage
	if err = json.Unmarshal([]byte(`{"type":"propose","reason":"Ready","title":"Review","instruction":"Read the plan","sources":["`+source+`"]}`), &op); err != nil {
		t.Fatal(err)
	}
	raw, err := gate.CounselRecommendation(ctx, state.DB, advisor, op, nil)
	if err != nil {
		t.Fatal(err)
	}
	var roster struct {
		Counsel struct{ Recommendations []struct{ ID string } }
	}
	if err = json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	card := roster.Counsel.Recommendations[0].ID
	opened := 0
	decide := func(caller, decision string, revision int, ok bool) {
		t.Helper()
		raw, _ := json.Marshal(map[string]any{"type": "decide", "decision": decision, "id": card, "expectedRevision": revision})
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		_, err := gate.DecideCounsel(ctx, state.DB, caller, fields, func(id string) error {
			if id != advisor {
				t.Fatal("wrong approval recipient")
			}
			opened++
			return nil
		}, runtime.CommitCounselNote)
		if (err == nil) != ok {
			t.Fatalf("decision %s with revision %d: %v", decision, revision, err)
		}
	}
	decide(advisor, "approve", 1, false)
	decide("", "later", 1, true)
	decide("", "approve", 1, false)
	if opened != 0 {
		t.Fatal("stale or agent approval opened Boss")
	}
	if _, err = state.DB.Exec(`CREATE TRIGGER reject_decision BEFORE UPDATE ON boss_coordinator BEGIN SELECT RAISE(ABORT,'inject'); END`); err != nil {
		t.Fatal(err)
	}
	decide("", "approve", 2, false)
	if _, err = state.DB.Exec("DROP TRIGGER reject_decision"); err != nil {
		t.Fatal(err)
	}
	row, err := state.Live.Get(advisor)
	if err != nil || strings.Contains(string(row["messages"]), "Approved") || strings.Contains(string(row["queued_messages"]), "Deliver") {
		t.Fatal("failed approval escaped transaction")
	}
	decide("", "approve", 2, true)
	decide("", "dismiss", 3, false)
	reloaded, err := storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	row, err = reloaded.Hydrate(ctx, advisor)
	if err != nil {
		t.Fatal(err)
	}
	if ready, err := reloaded.CounselQueueReady(ctx, advisor, row, boss.AuthorizeCounselQueue); err != nil || !ready {
		t.Fatalf("cold approval missing: %v", err)
	}
	row["queued_messages"] = json.RawMessage(strings.ReplaceAll(string(row["queued_messages"]), "Deliver", "Rewrite"))
	if ready, err := reloaded.CounselQueueReady(ctx, advisor, row, boss.AuthorizeCounselQueue); err != nil || ready {
		t.Fatalf("altered approval accepted: %v", err)
	}
	if strings.Count(string(row["messages"]), "Saved for later") != 1 || strings.Count(string(row["messages"]), "Approved") != 1 {
		t.Fatal("wrong decision history")
	}
	// Send uses the approval revision even though the record itself has advanced.
	send := func(caller string, revision int, ok bool) json.RawMessage {
		t.Helper()
		payload, _ := json.Marshal(map[string]any{"type": "send", "id": card, "expectedRevision": revision})
		var action map[string]json.RawMessage
		if err := json.Unmarshal(payload, &action); err != nil {
			t.Fatal(err)
		}
		saved, err := gate.SendCounsel(ctx, state.DB, caller, action, runtime.DeliverCounselInstruction)
		if (err == nil) != ok {
			t.Fatalf("send revision %d: %v", revision, err)
		}
		return saved
	}
	send("", 2, false)
	send(source, 2, false)
	send(advisor, 3, false)
	pending := send(advisor, 2, true)
	if !strings.Contains(string(pending), `"status":"deliveryPending"`) {
		t.Fatal("missing delivery marker")
	}
	send(advisor, 2, true)
	loaded, err := storage.LoadLiveSessions(ctx, state.DB)
	if err != nil {
		t.Fatal(err)
	}
	target, err := loaded.Hydrate(ctx, source)
	if err != nil {
		t.Fatal(err)
	}
	var queue []struct{ ID, Content string }
	if err = json.Unmarshal(target["queued_messages"], &queue); err != nil || len(queue) != 1 || queue[0].ID != card || !strings.Contains(queue[0].Content, "Read the plan") {
		t.Fatalf("saved mirror: %+v %v", queue, err)
	}
	if ready, err := loaded.CounselQueueReady(ctx, source, target, boss.AuthorizeCounselQueue); err != nil || !ready {
		t.Fatalf("approved queue unavailable: %v", err)
	}
	target["queued_messages"] = json.RawMessage(strings.ReplaceAll(string(target["queued_messages"]), "Read the plan", "Replace the plan"))
	if ready, err := loaded.CounselQueueReady(ctx, source, target, boss.AuthorizeCounselQueue); err != nil || ready {
		t.Fatalf("modified instruction accepted: %v", err)
	}
	reconciled, err := gate.ReconcileCounselDelivery(ctx, state.DB, pending, runtime.CommitCounselNote)
	if err != nil || !strings.Contains(string(reconciled), `"status":"deliveryPending"`) {
		t.Fatal("parking falsely reported delivery")
	}

}
