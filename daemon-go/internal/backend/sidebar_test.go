package backend

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func sidebarCommand(generation int, edit map[string]any, expected any, revision any) map[string]any {
	return map[string]any{"type": "applySidebarIntent", "intent": map[string]any{
		"client_id": fixtureProject, "operation_id": fmt.Sprintf("10000000-0000-4000-8000-%012d", generation), "generation": generation, "edit": edit, "expected": expected, "expected_revision": revision}}
}

func sidebarArchive(stamp any) map[string]any {
	return map[string]any{"type": "task", "id": fixtureID, "edit": map[string]any{"type": "archive", "archived_at": stamp}}
}

func TestSidebarRustReplay(t *testing.T) {
	root, rustRoot := t.TempDir(), t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	seedHydrationDB(t, rustRoot, true, false, false, false).Close()
	live, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	const file = "app.sidebar-receipts.json"
	b := &FixtureMetadataBackend{Sessions: live, SidebarPath: filepath.Join(root, file)}
	goClient, rust := worktreeOracleClientsIn(t, b, rustRoot)
	request := nativeRequester(t)
	archive := sidebarCommand(1, sidebarArchive(123), nil, nil)
	restore := sidebarCommand(2, sidebarArchive(nil), sidebarArchive(nil), nil)
	stale := sidebarCommand(3, sidebarArchive(432), nil, 99)
	rename := func(title string) map[string]any {
		return map[string]any{"type": "task", "id": fixtureID, "edit": map[string]any{"type": "rename", "title": title}}
	}
	first := sidebarCommand(1, rename("First"), rename("Task"), nil)
	second := sidebarCommand(2, rename("Second"), rename("Task"), nil)
	conflict := sidebarCommand(3, rename("Third"), rename("Task"), nil)
	conflict["intent"].(map[string]any)["client_id"] = fixtureID
	for n, cmd := range []map[string]any{archive, archive, restore, archive, stale, stale, first, second, conflict, conflict} {
		got, want := request(goClient, 5101+n, cmd), request(rust, 5101+n, cmd)
		for _, reply := range []map[string]any{got, want} {
			result := reply["result"].(map[string]any)
			if result["type"] != []string{"task", "task", "task", "superseded", "blocked", "blocked", "task", "task", "blocked", "blocked"}[n] {
				t.Fatalf("step %d: %v", n, result)
			}
			if row, ok := result["session"].(map[string]any); ok {
				delete(row, "updated_at")
			}
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("step %d: Go %v Rust %v", n, got, want)
		}
		var receipts [2]any
		for j, path := range []string{b.SidebarPath, filepath.Join(rustRoot, file)} {
			raw, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(raw, &receipts[j]); err != nil {
				t.Fatal(err)
			}
		}
		if !reflect.DeepEqual(receipts[0], receipts[1]) {
			t.Fatalf("receipt mismatch %v", receipts)
		}
	}
}

func sidebarApply(t *testing.T, b *FixtureMetadataBackend, cmd map[string]any) sidebarResult {
	t.Helper()
	raw, err := json.Marshal(cmd)
	if err != nil {
		t.Fatal(err)
	}
	out, err := b.applySidebar(t.Context(), raw)
	if err != nil {
		t.Fatal(err)
	}
	var reply struct {
		Payload struct{ Result sidebarResult }
	}
	if err := json.Unmarshal(out, &reply); err != nil {
		t.Fatal(err)
	}
	return reply.Payload.Result
}
func TestSidebarInterruptedAndCorruptReceipts(t *testing.T) {
	path := filepath.Join(t.TempDir(), "app.sidebar-receipts.json")
	cmd := sidebarCommand(1, sidebarArchive(123), nil, nil)
	pending, _ := json.Marshal([]any{map[string]any{"intent": cmd["intent"], "result": nil}})
	for _, data := range []string{string(pending), "[", "null"} {
		if err := os.WriteFile(path, []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
		b := &FixtureMetadataBackend{SidebarPath: path}
		result := sidebarApply(t, b, cmd)
		if result.Type != "blocked" || result.Reason == "" {
			t.Fatal(result)
		}
		if raw, err := os.ReadFile(path); err != nil || string(raw) != data {
			t.Fatalf("overwrote receipt %v", err)
		}
	}
}
func TestSidebarBossRevisionAndRestart(t *testing.T) {
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	state := fmt.Sprintf(`{"revision":7,"deliverables":[{"id":%q,"dormantAt":5,"updatedAt":1}]}`, fixtureID)
	if _, err := boss.SaveSnapshot(t.Context(), db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	b := &FixtureMetadataBackend{SidebarPath: filepath.Join(root, "app.sidebar-receipts.json"), SidebarBoss: &SidebarBoss{DB: db, Gate: gate}}
	edit := map[string]any{"type": "deliverableDormant", "id": fixtureID, "dormant": false}
	if result := sidebarApply(t, b, sidebarCommand(1, edit, nil, 6)); result.Type != "blocked" {
		t.Fatal(result)
	}
	cmd := sidebarCommand(2, edit, nil, 7)
	for range 2 {
		b.receipts = nil
		result := sidebarApply(t, b, cmd)
		var snapshot struct {
			Revision     int
			Deliverables []struct {
				DormantAt *int
				UpdatedAt int
			}
		}
		if json.Unmarshal(result.State, &snapshot) != nil || snapshot.Revision != 8 || len(snapshot.Deliverables) != 1 || snapshot.Deliverables[0].DormantAt != nil || snapshot.Deliverables[0].UpdatedAt <= 1 {
			t.Fatalf("%s %s %s", result.Type, result.Reason, result.State)
		}
	}
}
