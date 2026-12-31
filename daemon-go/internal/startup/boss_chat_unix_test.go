//go:build darwin || linux

package startup

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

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
	var queue []struct{ Content string }
	if json.Unmarshal(row["queued_messages"], &queue) != nil || len(queue) != 1 || !strings.HasPrefix(queue[0].Content, "Plan my change\n\n") || !strings.Contains(queue[0].Content, "plans/draft.md") {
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
