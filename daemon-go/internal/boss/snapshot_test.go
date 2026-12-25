package boss

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	_ "github.com/mattn/go-sqlite3"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func testDB(t *testing.T) *sql.DB {
	t.Helper()
	db, err := sql.Open("sqlite3", filepath.Join(t.TempDir(), "boss.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(string(schema)); err != nil {
		t.Fatal(err)
	}
	return db
}
func exec(t *testing.T, db *sql.DB, q string, args ...any) {
	t.Helper()
	if _, err := db.Exec(q, args...); err != nil {
		t.Fatal(err)
	}
}
func payload(t *testing.T, db *sql.DB, data string) string {
	t.Helper()
	sum := sha256.Sum256([]byte(data))
	digest := hex.EncodeToString(sum[:])
	exec(t, db, "INSERT INTO boss_payloads VALUES (?,?)", digest, data)
	return digest
}
func addRecord(t *testing.T, db *sql.DB, collection, parent, id string, position int, data string) {
	t.Helper()
	exec(t, db, "INSERT INTO boss_records (collection,parent_id,id,position,data) VALUES (?,?,?,?,?)", collection, parent, id, position, data)
}

func TestReadSnapshotInTransactionSeesUncommittedBossChanges(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	if _, err = conn.ExecContext(ctx, `INSERT INTO boss_coordinator VALUES (1,1,7,'{"employees":[]}')`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO boss_records (collection,parent_id,id,position,data) VALUES ('employees','','"employee"',0,'{"sessionId":"employee"}')`); err != nil {
		t.Fatal(err)
	}
	got, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || revision != 7 || !sameJSON(string(got), `{"employees":[{"sessionId":"employee"}]}`) {
		t.Fatalf("transaction snapshot: %s revision %d: %v", got, revision, err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	got, revision, err = ReadSnapshot(ctx, db)
	if err != nil || got != nil || revision != 0 {
		t.Fatalf("rollback retained Boss state: %s revision %d: %v", got, revision, err)
	}
}
func TestReadSnapshotRestoresNestedRecordsAndPayloads(t *testing.T) {
	db := testDB(t)
	exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,42,?)", `{"chains":[],"counsel":{"recommendations":[]},"untouched":9007199254740993}`)
	digest := payload(t, db, `{"payload":"user evidence"}`)
	id := `"<&界"`
	parent := `["chains","","\"<&界\""]`
	addRecord(t, db, "chains", "", id, 0, `{"id":"<&界","request":{"payload":"`+digest+`"},"steps":[],"history":[]}`)
	addRecord(t, db, "chains.steps", parent, "0", 0, `{"definition":{"payload":"`+digest+`"},"attempts":[],"approvals":[]}`)
	addRecord(t, db, "counsel.recommendations", "", `"rec"`, 0, `{"id":"rec"}`)
	got, revision, err := ReadSnapshot(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	if revision != 42 {
		t.Fatalf("revision %d", revision)
	}
	want := `{"chains":[{"id":"<&界","request":{"payload":"user evidence"},"steps":[{"definition":{"payload":"user evidence"},"attempts":[],"approvals":[]}],"history":[]}],"counsel":{"recommendations":[{"id":"rec"}]},"untouched":9007199254740993}`
	var a, b any
	da := json.NewDecoder(strings.NewReader(string(got)))
	da.UseNumber()
	if err := da.Decode(&a); err != nil {
		t.Fatal(err)
	}
	dbj := json.NewDecoder(strings.NewReader(want))
	dbj.UseNumber()
	if err := dbj.Decode(&b); err != nil {
		t.Fatal(err)
	}
	aj, _ := json.Marshal(a)
	bj, _ := json.Marshal(b)
	if string(aj) != string(bj) {
		t.Fatalf("got %s, want %s", got, want)
	}
}
func TestReadSnapshotRejectsCorruptStores(t *testing.T) {
	tests := []struct {
		name  string
		setup func(*testing.T, *sql.DB)
		want  string
	}{
		{"orphan without coordinator", func(t *testing.T, db *sql.DB) { addRecord(t, db, "employees", "", `"e"`, 0, `{}`) }, "without a coordinator"},
		{"unsupported version", func(t *testing.T, db *sql.DB) { exec(t, db, "INSERT INTO boss_coordinator VALUES (1,2,0,'{}')") }, "unsupported"},
		{"unreachable record", func(t *testing.T, db *sql.DB) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,'{}')")
			addRecord(t, db, "employees", "", `"e"`, 0, `{}`)
		}, "unreachable"},
		{"ordering", func(t *testing.T, db *sql.DB) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,'{\"employees\":[]}')")
			addRecord(t, db, "employees", "", `"e"`, 1, `{}`)
		}, "ordering"},
		{"missing payload", func(t *testing.T, db *sql.DB) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,'{\"employees\":[]}')")
			addRecord(t, db, "employees", "", `"e"`, 0, `{"requestFingerprint":{"payload":"missing"}}`)
		}, "missing Boss payload"},
		{"bad digest", func(t *testing.T, db *sql.DB) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,'{\"employees\":[]}')")
			exec(t, db, "INSERT INTO boss_payloads VALUES ('bad','{}')")
			addRecord(t, db, "employees", "", `"e"`, 0, `{"requestFingerprint":{"payload":"bad"}}`)
		}, "digest mismatch"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			db := testDB(t)
			tt.setup(t, db)
			_, _, err := ReadSnapshot(context.Background(), db)
			if err == nil || !strings.Contains(err.Error(), tt.want) {
				t.Fatalf("got %v, want %q", err, tt.want)
			}
		})
	}
}

func TestReadSnapshotRejectsInvalidUnicodeInStoredJSON(t *testing.T) {
	tests := []struct {
		name  string
		setup func(*testing.T, *sql.DB, string)
	}{
		{"coordinator", func(t *testing.T, db *sql.DB, invalid string) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,?)", invalid)
		}},
		{"record", func(t *testing.T, db *sql.DB, invalid string) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,?)", `{"employees":[]}`)
			addRecord(t, db, "employees", "", `"e"`, 0, invalid)
		}},
		{"payload", func(t *testing.T, db *sql.DB, invalid string) {
			exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,?)", `{"employees":[]}`)
			digest := payload(t, db, invalid)
			addRecord(t, db, "employees", "", `"e"`, 0, `{"requestFingerprint":{"payload":"`+digest+`"}}`)
		}},
	}
	for _, tt := range tests {
		for _, invalid := range []string{`{"value":"\ud800"}`, `{"value":"\udc00"}`, "{\"value\":\"\xff\"}"} {
			t.Run(tt.name, func(t *testing.T) {
				db := testDB(t)
				tt.setup(t, db, invalid)
				if _, _, err := ReadSnapshot(context.Background(), db); err == nil {
					t.Fatalf("accepted invalid Unicode %q", invalid)
				}
			})
		}
	}
}

func TestReadSnapshotAcceptsPairedSurrogates(t *testing.T) {
	db := testDB(t)
	exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,0,?)", `{"value":"\ud83d\ude00"}`)
	raw, _, err := ReadSnapshot(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	var result map[string]string
	if err := json.Unmarshal(raw, &result); err != nil || result["value"] != "😀" {
		t.Fatalf("unexpected value %s: %v", raw, err)
	}
}
