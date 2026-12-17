package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestTranscriptIndexRevisionAndAtomicRollback(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	session := "00000000-0000-4000-8000-000000000001"
	activity := "00000000-0000-4000-8000-000000000002"
	compact := `{"title":"cmd"}`
	input := TranscriptIndexInput{SessionID: session, QueuedMessages: `[]`, SessionHeader: `{"id":"header"}`, Entries: []TranscriptIndexEntry{{ID: activity, Kind: "activity", Fingerprint: 9, Compact: &compact, Payloads: []TranscriptIndexPayload{{Field: "output", Fingerprint: 1, Content: []byte("first")}}}}}
	batch, err := PrepareTranscriptIndex(input)
	if err != nil {
		t.Fatal(err)
	}
	input.Entries[0].Payloads[0].Content[0] = 'X'
	commit := func(b *TranscriptIndexBatch) uint64 {
		t.Helper()
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		revision, err := b.Write(ctx, conn)
		if err != nil {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
		return revision
	}
	if rev := commit(batch); rev != 1 {
		t.Fatalf("initial revision %d", rev)
	}
	if rev := commit(batch); rev != 1 {
		t.Fatalf("unchanged revision %d", rev)
	}
	var content []byte
	if err := conn.QueryRowContext(ctx, "SELECT content FROM transcript_payloads WHERE session_id=?", session).Scan(&content); err != nil || string(content) != "first" {
		t.Fatalf("payload %q: %v", content, err)
	}
	// Exact bytes matter even if the supplied fingerprint collides.
	input.Entries[0].Payloads[0].Content = []byte("later")
	updated, err := PrepareTranscriptIndex(input)
	if err != nil {
		t.Fatal(err)
	}
	if rev := commit(updated); rev != 2 {
		t.Fatalf("payload revision %d", rev)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_head BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'failed head'); END`); err != nil {
		t.Fatal(err)
	}
	input.Entries = nil
	removed, err := PrepareTranscriptIndex(input)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if _, err = removed.Write(ctx, conn); err == nil {
		t.Fatal("expected failure")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	var rev, count int
	if err = conn.QueryRowContext(ctx, "SELECT revision,entry_count FROM transcript_heads WHERE session_id=?", session).Scan(&rev, &count); err != nil || rev != 2 || count != 1 {
		t.Fatalf("rollback head %d/%d: %v", rev, count, err)
	}
	if err = conn.QueryRowContext(ctx, "SELECT content FROM transcript_payloads WHERE session_id=?", session).Scan(&content); err != nil || string(content) != "later" {
		t.Fatalf("rollback payload %q: %v", content, err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_head"); err != nil {
		t.Fatal(err)
	}
	if rev := commit(removed); rev != 3 {
		t.Fatalf("removal revision %d", rev)
	}
	if err = conn.QueryRowContext(ctx, "SELECT count(*) FROM transcript_payloads WHERE session_id=?", session).Scan(&count); err != nil || count != 0 {
		t.Fatalf("obsolete payload count %d: %v", count, err)
	}
}

func TestTranscriptIndexRepairsPayloadDeletedByAnotherConnection(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const session = "00000000-0000-4000-8000-000000000001"
	const activity = "00000000-0000-4000-8000-000000000002"
	batch, err := PrepareTranscriptIndex(TranscriptIndexInput{SessionID: session, QueuedMessages: `[]`, SessionHeader: `{}`, Entries: []TranscriptIndexEntry{{ID: activity, Kind: "activity", Payloads: []TranscriptIndexPayload{{Field: "output", Content: []byte("output text")}}}}})
	if err != nil {
		t.Fatal(err)
	}
	write := func() {
		t.Helper()
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if _, err := batch.Write(ctx, conn); err != nil {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
	}
	write()
	other, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	deleted, err := other.ExecContext(ctx, `DELETE FROM transcript_payloads WHERE session_id=? AND entry_id=?`, session, activity)
	if err != nil {
		_ = other.Close()
		t.Fatal(err)
	}
	if count, err := deleted.RowsAffected(); err != nil || count != 1 {
		_ = other.Close()
		t.Fatalf("expected to delete one payload: %d %v", count, err)
	}
	if err = other.Close(); err != nil {
		t.Fatal(err)
	}
	write()
	var content []byte
	if err = conn.QueryRowContext(ctx, `SELECT content FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field='output'`, session, activity).Scan(&content); err != nil || string(content) != "output text" {
		t.Fatalf("payload was not restored: %q %v", content, err)
	}
}
