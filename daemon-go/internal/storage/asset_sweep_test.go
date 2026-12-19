package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

func TestAssetSweepPreservesReferencesAndGracePeriod(t *testing.T) {
	ctx := context.Background()
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	for _, q := range []string{`CREATE TABLE session_details(session_id TEXT, data TEXT, tool_text_fields INTEGER)`, `CREATE TABLE messages(attachments TEXT)`, `CREATE TABLE transcript_payloads(session_id TEXT, field TEXT, content TEXT)`} {
		if _, err = db.Exec(q); err != nil {
			t.Fatal(err)
		}
	}
	root := t.TempDir()
	bs, as := NewBlobStore(root), NewAttachmentStore(root)
	now := time.Now()
	old := now.Add(-2 * time.Hour)
	blobs := make([]string, 5)
	attachments := make([]StoredAttachment, 5)
	for i := range blobs {
		ref, path, e := bs.Store("application/octet-stream", []byte(fmt.Sprintf("blob-%d", i)))
		if e != nil {
			t.Fatal(e)
		}
		blobs[i] = ref
		attachments[i], err = as.Import("fixture.txt", false, []AttachmentEntry{{Data: []byte("fixture")}})
		if err != nil {
			t.Fatal(err)
		}
		if i != 4 {
			if e = os.Chtimes(path, old, old); e != nil {
				t.Fatal(e)
			}
			dir := filepath.Dir(filepath.Dir(attachments[i].Path))
			if e = os.Chtimes(dir, old, old); e != nil {
				t.Fatal(e)
			}
		}
	}
	if _, err = db.Exec(`INSERT INTO session_details VALUES ('s', ?, 1)`, fmt.Sprintf(`{"nested":["%s","%s"]}`, blobs[0], attachments[0].Reference)); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`INSERT INTO messages VALUES (?)`, fmt.Sprintf(`["%s"]`, attachments[1].Reference)); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`INSERT INTO transcript_payloads VALUES ('s', 'output', ?)`, blobs[1]); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "composer-drafts.json"), []byte(fmt.Sprintf(`{"attachment":"%s","blob":"%s"}`, attachments[2].Reference, blobs[2])), 0600); err != nil {
		t.Fatal(err)
	}
	staging := filepath.Join(root, "attachments", ".00000000-0000-4000-8000-000000000001.tmp")
	if err = os.MkdirAll(staging, 0755); err != nil {
		t.Fatal(err)
	}
	if err = os.Chtimes(staging, old, old); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`ALTER TABLE messages RENAME TO unavailable_messages`); err != nil {
		t.Fatal(err)
	}
	if err = SweepAssets(ctx, db, root, now); err == nil {
		t.Fatal("missing reference table accepted")
	}
	if _, err = os.Stat(attachments[3].Path); err != nil {
		t.Fatalf("failed sweep deleted attachment: %v", err)
	}
	if _, err = db.Exec(`ALTER TABLE unavailable_messages RENAME TO messages`); err != nil {
		t.Fatal(err)
	}
	if err = SweepAssets(ctx, db, root, now); err != nil {
		t.Fatal(err)
	}
	for _, i := range []int{0, 1, 2, 4} {
		if _, err = bs.Read(blobs[i]); err != nil {
			t.Fatalf("live or recent blob %d lost: %v", i, err)
		}
		if _, err = as.Read(attachments[i].Reference, attachments[i].Path); err != nil {
			t.Fatalf("live or recent attachment %d lost: %v", i, err)
		}
	}
	if _, err = bs.Read(blobs[3]); !os.IsNotExist(err) {
		t.Fatalf("old unreferenced blob retained: %v", err)
	}
	if _, err = os.Stat(attachments[3].Path); !os.IsNotExist(err) {
		t.Fatalf("old unreferenced attachment retained: %v", err)
	}
	if _, err = os.Stat(staging); err != nil {
		t.Fatalf("in-flight staging removed: %v", err)
	}
	id := strings.TrimPrefix(attachments[0].Reference, "waku-attachment:v2:")
	if _, err = db.Exec(`UPDATE session_details SET data = ?`, fmt.Sprintf(`{"legacy":"waku-attachment:%s"}`, id)); err != nil {
		t.Fatal(err)
	}
	if err = SweepAssets(ctx, db, root, now); err != nil {
		t.Fatal(err)
	}
	if _, err = as.Read(attachments[0].Reference, attachments[0].Path); err != nil {
		t.Fatalf("legacy reference did not protect snapshot: %v", err)
	}
}

func sweepPastGrace(t *testing.T, db *sql.DB, root string) {
	t.Helper()
	_, orphan, err := NewBlobStore(root).Store("application/octet-stream", []byte("orphan"))
	if err != nil {
		t.Fatal(err)
	}
	if err := SweepAssets(t.Context(), db, root, time.Now().Add(2*assetSweepGrace)); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(orphan); !os.IsNotExist(err) {
		t.Fatalf("sweep did not remove control blob: %v", err)
	}
}

func TestAssetSweepKeepsUnloadedTranscriptBlob(t *testing.T) {
	ctx := t.Context()
	f := newSavedTranscript(t, 1)
	db := f.writer.db
	blobs := NewBlobStore(f.root)
	payload := bytes.Repeat([]byte{4}, 32*1024)
	f.activities[0]["image_urls"] = []string{pngDataURL(payload)}
	row := f.session(t)
	input := &SessionSaveInput{
		Projects: []Project{{ID: metadataString(row, "project_id"), Name: "project", Path: "/p", CreatedAt: 1}},
		Sessions: []map[string]json.RawMessage{row},
	}
	plan, err := f.writer.PrepareFixtureTaskStateSave(ctx, input, false, nil, NewProjectlessStore(filepath.Join(f.root, "projects")), blobs, 100)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.writer.CommitFixtureTaskStateSave(ctx, plan); err != nil {
		t.Fatal(err)
	}

	cold := persistedCatalog(t, db)
	list, err := cold.Get(transcriptTask)
	if err != nil || list == nil || sessionDetailLoaded(list) {
		t.Fatalf("expected unloaded transcript: %v", err)
	}
	sweepPastGrace(t, db, f.root)
	restored, err := persistedCatalog(t, db).Hydrate(ctx, transcriptTask)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []struct {
		Content struct {
			Data []struct {
				URLs []string `json:"image_urls"`
			}
		}
	}
	if err := json.Unmarshal(restored["transcript_blocks"], &blocks); err != nil || len(blocks) != 1 || len(blocks[0].Content.Data) != 1 || len(blocks[0].Content.Data[0].URLs) != 1 {
		t.Fatalf("missing activity blob: %v", err)
	}
	ref := blocks[0].Content.Data[0].URLs[0]
	if got, err := blobs.Read(ref); err != nil || !bytes.Equal(got, payload) {
		t.Fatalf("stored activity bytes %d: %v", len(got), err)
	}
}

func TestAssetSweepKeepsDraftOnlyClipboardBlob(t *testing.T) {
	root := t.TempDir()
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	migrations := repositoryMigrations(t)
	requireMigrationCount(t, conn, migrations, len(migrations))
	payload := bytes.Repeat([]byte{9}, 1024)
	ref, path, err := NewBlobStore(root).Store("image/png", payload)
	if err != nil {
		t.Fatal(err)
	}
	draft := json.RawMessage(fmt.Sprintf(`{"new_sessions":{"00000000-0000-4000-8000-000000000001":{"attachments":[{"path":%q,"mention":%q,"name":"image.png","is_dir":false,"is_image":true,"blob_reference":%q}]}}}`, path, path, ref))
	if err := NewComposerDraftStore(root).Save(draft, 1); err != nil {
		t.Fatal(err)
	}
	sweepPastGrace(t, db, root)
	if got, err := os.ReadFile(path); err != nil || !bytes.Equal(got, payload) {
		t.Fatalf("clipboard bytes %d: %v", len(got), err)
	}
}
