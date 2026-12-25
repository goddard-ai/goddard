package boss

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

func TestResolvePromptTargetRotationAndLegacyAliases(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,boss_managed INTEGER NOT NULL,archived_at INTEGER)`)
	ids := []string{
		"10000000-0000-4000-8000-000000000001", // Boss project
		"10000000-0000-4000-8000-000000000002", // current
		"10000000-0000-4000-8000-000000000003", // counsel
		"10000000-0000-4000-8000-000000000004", // old
		"10000000-0000-4000-8000-000000000005", // pending successor
		"10000000-0000-4000-8000-000000000006", // legacy archived chat
		"10000000-0000-4000-8000-000000000007", // retired employee
		"10000000-0000-4000-8000-000000000008", // planning
		"10000000-0000-4000-8000-000000000009", // ordinary
	}
	state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"counsel":{"sessionId":%q,"recommendations":[]},"employees":[],"retiredEmployees":[{"sessionId":%q}],"planning":[{"sessionId":%q}]}`, ids[0], ids[1], ids[2], ids[6], ids[7])
	if _, err := SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{ids[5], ids[6], ids[7], ids[8]} {
		exec(t, db, `INSERT INTO sessions VALUES (?,?,1,1)`, id, ids[0])
	}
	// An ordinary task outside the Boss project is not an alias.
	exec(t, db, `UPDATE sessions SET project_id=? WHERE id=?`, ids[8], ids[8])
	intent := func(old, next string) string {
		return fmt.Sprintf(`{"bossId":%q,"oldSessionId":%q,"oldGeneration":0,"newSessionId":%q,"createdAt":1}`, ids[0], old, next)
	}
	data := fmt.Sprintf(`{"intent":%s,"rotations":[%s]}`, intent(ids[1], ids[4]), intent(ids[3], ids[1]))
	journal, err := parsePromptRotationJournal([]byte(data))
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
	for _, tc := range []struct{ target, want string }{
		{ids[1], ids[1]}, {ids[2], ids[2]}, {ids[3], ids[1]}, {ids[4], ids[1]},
		{ids[5], ids[1]}, {ids[6], ids[6]}, {ids[7], ids[7]}, {ids[8], ids[8]},
	} {
		got, err := ResolvePromptTargetInTransaction(ctx, conn, journal, tc.target)
		if err != nil || got != tc.want {
			t.Fatalf("target %s: %s, %v; want %s", tc.target, got, err, tc.want)
		}
	}
	// An unpublished Boss pointer does not create a replacement address.
	if _, err = conn.ExecContext(ctx, `UPDATE boss_coordinator SET data=json_set(data,'$.sessionId',NULL)`); err != nil {
		t.Fatal(err)
	}
	got, err := ResolvePromptTargetInTransaction(ctx, conn, journal, ids[3])
	if err != nil || got != ids[3] {
		t.Fatalf("missing owner: %s, %v", got, err)
	}
}

func TestLoadPromptRotationJournalRejectsMalformedIdentity(t *testing.T) {
	path := filepath.Join(t.TempDir(), "rotation.json")
	if _, err := LoadPromptRotationJournal(path); err != nil {
		t.Fatal(err)
	}
	for _, raw := range []string{`null`, `{"rotations":null}`, `{"intent":{}}`, `{"rotations":[{"bossId":"bad"}]}`} {
		if err := os.WriteFile(path, []byte(raw), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := LoadPromptRotationJournal(path); err == nil {
			t.Fatalf("accepted %s", raw)
		}
	}
}
