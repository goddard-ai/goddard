package storage

import (
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestRenameFriendSessions(t *testing.T) {
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	original := "Old"
	for i, peer := range []string{"a", "a", "b"} {
		col := SessionColumns{ID: "00000000-0000-4000-8000-00000000000" + string(rune('1'+i)), ProjectID: "00000000-0000-4000-8000-000000000009", Title: "Chat", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, FriendPeerID: &peer, FriendPeerName: &original}
		row, err := ProjectSession(col)
		if err != nil {
			t.Fatal(err)
		}
		raw, _ := json.Marshal(row)
		var fields sessionFields
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		if err = live.Put(fields); err != nil {
			t.Fatal(err)
		}
		delete(fields, "detail_loaded")
		create, err := PrepareIndexedNewSessionWrite(col, fields)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = create.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
		if i == 0 {
			if _, _, err = live.BeginSessionUpdate(ctx, col.ID); err != nil {
				t.Fatal(err)
			}
		}
	}
	if err := live.RenameFriendSessions(ctx, "a", "New"); err != nil {
		t.Fatal(err)
	}
	_, rows := live.MetadataSnapshot()
	for _, row := range rows {
		want := "New"
		if metadataString(row, "friend_peer_id") == "b" {
			want = "Old"
		}
		var saved string
		if err := conn.QueryRowContext(ctx, "SELECT friend_peer_name FROM sessions WHERE id=?", metadataString(row, "id")).Scan(&saved); err != nil {
			t.Fatal(err)
		}
		if metadataString(row, "friend_peer_name") != want || saved != want {
			t.Fatal("wrong peer label")
		}
	}
	if sessionDetailLoaded(rows[1]) {
		t.Fatal("cold session hydrated")
	}
}
