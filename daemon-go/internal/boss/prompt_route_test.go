package boss

import (
	"context"
	"errors"
	"fmt"
	"testing"
)

func TestPromptRouteUsesTransactionalRolesAndRotation(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,boss_managed INTEGER NOT NULL,archived_at INTEGER)`)
	ids := []string{
		"10000000-0000-4000-8000-000000000001", // project
		"10000000-0000-4000-8000-000000000002", // Boss
		"10000000-0000-4000-8000-000000000003", // Counsel
		"10000000-0000-4000-8000-000000000004", // planning
		"10000000-0000-4000-8000-000000000005", // employee
		"10000000-0000-4000-8000-000000000006", // retired employee
		"10000000-0000-4000-8000-000000000007", // ordinary
		"10000000-0000-4000-8000-000000000008", // old Boss
		"10000000-0000-4000-8000-000000000009", // legacy archived Boss
		"10000000-0000-4000-8000-000000000010", // staged Boss
	}
	state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"counsel":{"sessionId":%q,"recommendations":[]},"planning":[{"sessionId":%q}],"employees":[{"sessionId":%q}],"retiredEmployees":[{"sessionId":%q}]}`, ids[0], ids[1], ids[2], ids[3], ids[4], ids[5])
	if _, err := SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	exec(t, db, `INSERT INTO sessions VALUES (?,?,1,1)`, ids[8], ids[0])
	journal, err := parsePromptRotationJournal([]byte(fmt.Sprintf(`{"rotations":[{"bossId":%q,"oldSessionId":%q,"newSessionId":%q,"oldGeneration":0,"createdAt":1}]}`, ids[0], ids[7], ids[1])))
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	for _, tc := range []struct {
		sender, target int
		kind           PromptRouteKind
		resolved       int
	}{
		{6, 6, PromptRouteOrdinary, 6},
		{1, 6, PromptRouteOrdinary, 6},
		{3, 6, PromptRouteOrdinary, 6},
		{6, 4, PromptRouteControl, 4},
		{6, 5, PromptRouteOrdinary, 5},
		{2, 6, PromptRouteCounsel, 6},
		{2, 4, PromptRouteCounsel, 4},
		{6, 7, PromptRouteControl, 1},
	} {
		route, err := ResolvePromptRouteInTransaction(ctx, conn, journal, ids[tc.sender], ids[tc.target])
		if err != nil || route.Kind != tc.kind || route.Target != ids[tc.resolved] {
			t.Fatalf("route %d -> %d: %+v, %v", tc.sender, tc.target, route, err)
		}
	}
	alias, err := ResolvePromptRouteInTransaction(ctx, conn, journal, ids[6], ids[7])
	if err != nil || alias.AddressedTarget.Managed() || !alias.ResolvedTarget.Boss {
		t.Fatalf("rotation lost addressed or resolved role: %+v, %v", alias, err)
	}
	for _, sender := range []int{4, 5} {
		if _, err := ResolvePromptRouteInTransaction(ctx, conn, journal, ids[sender], ids[6]); !errors.Is(err, ErrEmployeePrompt) {
			t.Fatalf("employee %d was not refused before rotation lookup: %v", sender, err)
		}
	}
	staged, err := parsePromptRotationJournal([]byte(fmt.Sprintf(`{"intent":{"bossId":%q,"oldSessionId":%q,"newSessionId":%q,"oldGeneration":0,"createdAt":1}}`, ids[0], ids[7], ids[9])))
	if err != nil {
		t.Fatal(err)
	}
	active, err := parsePromptRotationJournal([]byte(fmt.Sprintf(`{"intent":{"bossId":%q,"oldSessionId":%q,"newSessionId":%q,"oldGeneration":0,"createdAt":1}}`, ids[0], ids[1], ids[2])))
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		id   int
		kind PromptRouteKind
	}{{1, PromptRouteOrdinary}, {2, PromptRouteCounsel}} {
		route, err := ResolvePromptRouteInTransaction(ctx, conn, active, ids[tc.id], ids[6])
		if err != nil || route.Kind != tc.kind {
			t.Fatalf("current Boss/Counsel %d was fenced: %+v, %v", tc.id, route, err)
		}
	}
	// No active pointer exists to distinguish these senders by alias alone.
	if _, err = conn.ExecContext(ctx, `UPDATE boss_coordinator SET data=json_set(data,'$.sessionId',NULL)`); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		id      int
		journal *PromptRotationJournal
	}{{7, journal}, {8, journal}, {9, staged}} {
		if _, err := ResolvePromptRouteInTransaction(ctx, conn, tc.journal, ids[tc.id], ids[6]); !errors.Is(err, ErrFencedBossPrompt) {
			t.Fatalf("fenced sender %d was accepted: %v", tc.id, err)
		}
	}
	// The admission must see a roster change made inside the same transaction.
	if _, err = conn.ExecContext(ctx, `INSERT INTO boss_records (collection,parent_id,id,position,data) VALUES ('employees','','"new"',1,?)`, fmt.Sprintf(`{"sessionId":%q}`, ids[6])); err != nil {
		t.Fatal(err)
	}
	if _, err = ResolvePromptRouteInTransaction(ctx, conn, journal, ids[6], ids[1]); !errors.Is(err, ErrEmployeePrompt) {
		t.Fatalf("new employee was not refused: %v", err)
	}
}
