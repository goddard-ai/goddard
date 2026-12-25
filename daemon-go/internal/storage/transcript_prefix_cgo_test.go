//go:build cgo

package storage

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage/sqlitetestutil"
)

func TestTranscriptPrefixSQLiteAllocationIsBounded(t *testing.T) {
	const child = "GODDARD_SQLITE_PREFIX_ALLOCATION_CHILD"
	if os.Getenv(child) == "" {
		cmd := exec.CommandContext(t.Context(), os.Args[0], "-test.run=^TestTranscriptPrefixSQLiteAllocationIsBounded$")
		cmd.Env = append(os.Environ(), child+"=1")
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("isolated SQLite allocation test: %v: %s", err, out)
		}
		return
	}
	f := newSavedTranscript(t, 1)
	large := strings.Repeat("a", 24<<20)
	f.messages[1]["content"] = large
	f.activities[0]["output"] = large
	f.save(t)
	if _, err := f.reader.ExecContext(t.Context(), "PRAGMA shrink_memory"); err != nil {
		t.Fatal(err)
	}
	baseline, _, err := sqlitetestutil.Memory(true)
	if err != nil {
		t.Fatal(err)
	}
	page, err := ReadTranscriptWindow(t.Context(), f.reader, TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "latest"}, DeferNavigation: true})
	if err != nil || page == nil || len(page.Entries) == 0 {
		t.Fatalf("read window: %v", err)
	}
	_, peak, err := sqlitetestutil.Memory(true)
	if err != nil {
		t.Fatal(err)
	}
	if delta := peak - baseline; delta > 8<<20 {
		t.Fatalf("bounded read used %d bytes of SQLite memory", delta)
	}
	for _, tc := range []struct{ entry, field string }{{f.ids[2], "content"}, {f.ids[1], "output"}} {
		baseline, _, err = sqlitetestutil.Memory(true)
		if err != nil {
			t.Fatal(err)
		}
		payload, err := ReadTranscriptPayload(t.Context(), f.reader, TranscriptPayloadRequest{SessionID: transcriptTask, EntryID: tc.entry, Field: tc.field, Offset: 10 << 20, Limit: 4096})
		if err != nil || payload == nil || payload.Offset != 10<<20 || len(payload.Content) != 4096 {
			t.Fatalf("%s range: %+v %v", tc.field, payload, err)
		}
		_, peak, err = sqlitetestutil.Memory(false)
		if err != nil {
			t.Fatal(err)
		}
		if delta := peak - baseline; delta > 8<<20 {
			t.Fatalf("%s range used %d bytes of SQLite memory", tc.field, delta)
		}
	}
	baseline, _, err = sqlitetestutil.Memory(true)
	if err != nil {
		t.Fatal(err)
	}
	chunk, total, found, err := readFindChunk(t.Context(), f.reader, transcriptTask, windowRow{kind: "message", id: f.ids[2]}, "content", 10<<20)
	if err != nil || !found || len(chunk) != 65536 || total != 24<<20 {
		t.Fatalf("find range: %d %d %v %v", len(chunk), total, found, err)
	}
	_, peak, err = sqlitetestutil.Memory(false)
	if err != nil {
		t.Fatal(err)
	}
	if delta := peak - baseline; delta > 8<<20 {
		t.Fatalf("find range used %d bytes of SQLite memory", delta)
	}
	baseline, _, err = sqlitetestutil.Memory(true)
	if err != nil {
		t.Fatal(err)
	}
	chunk, total, found, err = readFindChunk(t.Context(), f.reader, transcriptTask, windowRow{kind: "activity", id: f.ids[1]}, "output", 10<<20)
	if err != nil || !found || len(chunk) != 65536 || total != 24<<20 {
		t.Fatalf("activity find range: %d %d %v %v", len(chunk), total, found, err)
	}
	_, peak, err = sqlitetestutil.Memory(false)
	if err != nil {
		t.Fatal(err)
	}
	if delta := peak - baseline; delta > 8<<20 {
		t.Fatalf("activity find range used %d bytes of SQLite memory", delta)
	}
	baseline, _, err = sqlitetestutil.Memory(true)
	if err != nil {
		t.Fatal(err)
	}
	var prefix []byte
	if err := f.reader.QueryRowContext(t.Context(), `SELECT CAST(substr(CAST(content AS BLOB),1,32776) AS BLOB) FROM messages WHERE id=?`, f.ids[2]).Scan(&prefix); err != nil {
		t.Fatal(err)
	}
	_, peak, err = sqlitetestutil.Memory(false)
	if err != nil {
		t.Fatal(err)
	}
	if delta := peak - baseline; delta < 16<<20 {
		t.Fatalf("control failed to expose unbounded SQLite allocation: %d bytes", delta)
	}
}

func TestTranscriptPrefixUsesExistingSQLiteSnapshot(t *testing.T) {
	db, reader := sqliteConn(t, filepath.Join(t.TempDir(), "snapshot.db"))
	defer db.Close()
	defer reader.Close()
	writer, err := db.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer writer.Close()
	if _, err = writer.ExecContext(t.Context(), `CREATE TABLE messages(content TEXT, display_content TEXT); INSERT INTO messages VALUES ('before', 'original')`); err != nil {
		t.Fatal(err)
	}
	if _, err = reader.ExecContext(t.Context(), "BEGIN"); err != nil {
		t.Fatal(err)
	}
	defer reader.ExecContext(context.Background(), "ROLLBACK")
	var size int
	if err = reader.QueryRowContext(t.Context(), "SELECT octet_length(content) FROM messages").Scan(&size); err != nil {
		t.Fatal(err)
	}
	if _, err = writer.ExecContext(t.Context(), `UPDATE messages SET content='after', display_content='changed'`); err != nil {
		t.Fatal(err)
	}
	var content, display []byte
	if err = reader.QueryRowContext(t.Context(), `SELECT goddard_transcript_prefix(rowid,0), goddard_transcript_prefix(rowid,1) FROM messages`).Scan(&content, &display); err != nil {
		t.Fatal(err)
	}
	if string(content) != "before" || string(display) != "original" {
		t.Fatalf("prefix escaped read snapshot: %q %q", content, display)
	}
	if _, err = reader.ExecContext(t.Context(), "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = reader.QueryRowContext(t.Context(), `SELECT goddard_transcript_prefix(rowid,0) FROM messages`).Scan(&content); err != nil || string(content) != "after" {
		t.Fatalf("new snapshot: %q %v", content, err)
	}
	if _, err = reader.ExecContext(t.Context(), `CREATE VIEW prefix_view AS SELECT goddard_transcript_prefix(rowid,0) FROM messages`); err != nil {
		t.Fatal(err)
	}
	if err = reader.QueryRowContext(t.Context(), `SELECT * FROM prefix_view`).Scan(&content); err == nil {
		t.Fatal("private prefix reader was callable from a view")
	}
}

func TestTranscriptIncrementalRangesMatchSQLiteSubstr(t *testing.T) {
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "ranges.db"))
	defer db.Close()
	defer conn.Close()
	_, err := conn.ExecContext(t.Context(), `CREATE TABLE messages(content TEXT, display_content TEXT, attachments TEXT, atoms TEXT, notice TEXT); CREATE TABLE transcript_payloads(content BLOB)`)
	if err != nil {
		t.Fatal(err)
	}
	value := strings.Repeat("a🙂界ß", 12000)
	if _, err = conn.ExecContext(t.Context(), `INSERT INTO messages VALUES(?,?,?,?,?); INSERT INTO transcript_payloads VALUES(?)`, value, value, value, value, value, []byte(value)); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		table, field string
		selector     int
	}{{"messages", "content", 0}, {"messages", "display_content", 1}, {"messages", "attachments", 2}, {"messages", "atoms", 3}, {"messages", "notice", 4}, {"transcript_payloads", "content", 5}} {
		for _, span := range [][2]int64{{0, 0}, {0, 1}, {1, 7}, {32767, 65544}, {int64(len(value)) - 3, 12}, {int64(len(value)) + 10, 20}, {1 << 40, 32}} {
			var got, want []byte
			query := fmt.Sprintf(`SELECT goddard_transcript_range(rowid,%d,?,?), CAST(substr(CAST(%s AS BLOB),?+1,?) AS BLOB) FROM %s`, tc.selector, tc.field, tc.table)
			if err = conn.QueryRowContext(t.Context(), query, span[0], span[1], span[0], span[1]).Scan(&got, &want); err != nil {
				t.Fatal(err)
			}
			if !bytes.Equal(got, want) {
				t.Fatalf("%s.%s range %v differs", tc.table, tc.field, span)
			}
		}
	}
	if _, err = conn.ExecContext(t.Context(), `UPDATE messages SET notice=NULL`); err != nil {
		t.Fatal(err)
	}
	var absent []byte
	if err = conn.QueryRowContext(t.Context(), `SELECT `+transcriptMessageRangeSQL("notice")+` FROM messages`, 0, 10).Scan(&absent); err != nil || absent != nil {
		t.Fatalf("null range: %v %v", absent, err)
	}
}
