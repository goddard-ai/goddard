package storage

import (
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"
)

type rustMaintenance struct {
	Pending               []string
	Before, After, Around *TranscriptWindow
	LatestBounded         *TranscriptWindow `json:"latestBounded"`
	Pages                 *struct {
		Before *TranscriptWindow `json:"before"`
		After  *TranscriptWindow `json:"after"`
		Turn   *TranscriptWindow `json:"turn"`
	} `json:"pages"`
	Range, Payload   *TranscriptPayload
	Pruned, Repeated int
}

func TestRustStoreMatchesGoOversizedDirectionalPages(t *testing.T) {
	f := newSavedTranscript(t, 2)
	f.messages[2]["content"] = strings.Repeat("🙂\\\"<&>\u2028", 8000)
	f.messages[2]["display_content"] = strings.Repeat("文字<&>", 1600)
	f.save(t)
	turn := f.turns[1]["id"].(string)
	_, _, rust := maintainTranscriptCopy(t, f.reader, f.ids[1], f.ids[3], "pages", f.ids[4], f.ids[2], turn)
	if rust.Pages == nil {
		t.Fatal("Rust oracle omitted page results")
	}
	for _, tc := range []struct {
		name   string
		target TranscriptWindowTarget
		rust   *TranscriptWindow
	}{
		{"before", TranscriptWindowTarget{Kind: "before", Cursor: &TranscriptCursor{Seq: 4, EntryID: f.ids[4]}}, rust.Pages.Before},
		{"after", TranscriptWindowTarget{Kind: "after", Cursor: &TranscriptCursor{Seq: 2, EntryID: f.ids[2]}}, rust.Pages.After},
		{"turn", TranscriptWindowTarget{Kind: "turn", TurnID: &turn}, rust.Pages.Turn},
	} {
		t.Run(tc.name, func(t *testing.T) {
			limit, budget := uint32(1), uint32(4096)
			got := f.window(t, TranscriptWindowRequest{Target: tc.target, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
			if tc.rust == nil || len(tc.rust.Entries) != 1 || len(got.Entries) != 1 {
				t.Fatal("missing oversized entry")
			}
			g, r := got.Entries[0], tc.rust.Entries[0]
			if g.Seq != r.Seq || g.Data.Message["id"] != r.Data.Message["id"] || g.Data.Message["content"] != r.Data.Message["content"] || g.Data.Message["display_content"] != r.Data.Message["display_content"] || !reflect.DeepEqual(g.Data.ContentWindow, r.Data.ContentWindow) || !reflect.DeepEqual(g.Data.Payloads, r.Data.Payloads) || !reflect.DeepEqual(got.Previous, tc.rust.Previous) || !reflect.DeepEqual(got.Next, tc.rust.Next) {
				t.Fatal("Go and Rust returned different entries or cursors")
			}
		})
	}
}

func TestRustStoreMatchesGoOversizedAroundAnchor(t *testing.T) {
	for _, withDisplay := range []bool{false, true} {
		t.Run(fmt.Sprintf("display=%t", withDisplay), func(t *testing.T) {
			f := newSavedTranscript(t, 1)
			f.messages[0]["content"] = strings.Repeat("🙂\"\\<&>\u2028", 3000)
			f.messages[1]["content"] = f.messages[0]["content"]
			if withDisplay {
				f.messages[0]["display_content"] = strings.Repeat("文字<&>\u2028", 1600)
				f.messages[1]["display_content"] = f.messages[0]["display_content"]
			}
			f.save(t)
			_, _, rust := maintainTranscriptCopy(t, f.reader, f.ids[1], f.ids[0])
			limit, budget := uint32(1), uint32(4096)
			for _, test := range []struct {
				name   string
				target TranscriptWindowTarget
				rust   *TranscriptWindow
			}{{"around", TranscriptWindowTarget{Kind: "around", EntryID: &f.ids[0]}, rust.Around}, {"latest", TranscriptWindowTarget{Kind: "latest"}, rust.LatestBounded}} {
				goWindow := f.window(t, TranscriptWindowRequest{Target: test.target, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
				if test.rust == nil || len(test.rust.Entries) != 1 || len(goWindow.Entries) != 1 {
					t.Fatalf("missing %s anchor", test.name)
				}
				got, want := goWindow.Entries[0].Data, test.rust.Entries[0].Data
				for _, field := range []string{"content", "display_content"} {
					if got.Message[field] != want.Message[field] {
						t.Fatalf("%s %s inline prefix differs: Go %d bytes, Rust %d bytes", test.name, field, len(fmt.Sprint(got.Message[field])), len(fmt.Sprint(want.Message[field])))
					}
				}
				if !reflect.DeepEqual(got.ContentWindow, want.ContentWindow) || !reflect.DeepEqual(got.Payloads, want.Payloads) || !reflect.DeepEqual(goWindow.Previous, test.rust.Previous) {
					t.Fatalf("%s range descriptors or previous cursor differ", test.name)
				}
			}
		})
	}
}

func maintainTranscriptCopy(t *testing.T, conn *sql.Conn, activity ...string) (*sql.DB, *sql.Conn, rustMaintenance) {
	t.Helper()
	binary := os.Getenv("GODDARD_TRANSCRIPT_STORE_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_TRANSCRIPT_STORE_ORACLE to the Rust transcript_store_oracle example")
	}
	root := t.TempDir()
	snapshot := filepath.Join(root, "snapshot.db")
	// VACUUM INTO includes committed WAL pages without closing the live Go reader.
	if _, err := conn.ExecContext(t.Context(), "VACUUM INTO ?", snapshot); err != nil {
		t.Fatal(err)
	}
	input, err := os.Open(snapshot)
	if err != nil {
		t.Fatal(err)
	}
	defer input.Close()
	cmd := exec.CommandContext(t.Context(), binary, append([]string{transcriptTask}, activity...)...)
	cmd.Stdin = input
	cmd.Dir = root
	output, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("Rust transcript maintenance: %v: %s", err, output)
	}
	var result rustMaintenance
	if err := json.Unmarshal(output, &result); err != nil {
		t.Fatal(err)
	}
	db, reader := sqliteConn(t, filepath.Join(root, "maintained.db"))
	return db, reader, result
}

func TestRustStoreRecognizesGoLegacyConversion(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.messages = f.messages[:1]
	f.blocks = f.blocks[:0]
	f.save(t)
	db, conn := f.writer.db, f.reader
	ctx := t.Context()
	for _, table := range []string{"transcript_entries", "transcript_payloads", "transcript_turns", "transcript_heads"} {
		if _, err := conn.ExecContext(ctx, "DELETE FROM "+table+" WHERE session_id=?", transcriptTask); err != nil {
			t.Fatal(err)
		}
	}
	req := TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "latest"}}
	if page, err := ReadTranscriptWindow(ctx, conn, req); err != nil || page != nil {
		t.Fatalf("unexpected legacy window: %v", err)
	}
	_, _, legacy := maintainTranscriptCopy(t, conn)
	if legacy.Before != nil || !slices.Equal(legacy.Pending, []string{transcriptTask}) {
		t.Fatalf("pending before conversion: %v", legacy.Pending)
	}
	if ok, err := ConvertTranscript(ctx, db, transcriptTask); err != nil || !ok {
		t.Fatalf("convert: %t %v", ok, err)
	}
	_, reader, converted := maintainTranscriptCopy(t, conn)
	if converted.Pending == nil || len(converted.Pending) != 0 {
		t.Fatalf("pending after conversion: %v", converted.Pending)
	}
	page, err := ReadTranscriptWindow(ctx, reader, req)
	if err != nil || page == nil || len(page.Entries) != 1 || page.Entries[0].Data.Message["content"] != "question 0" || converted.Before == nil || len(converted.Before.Entries) != 1 || converted.Before.Entries[0].Data.Message["content"] != "question 0" {
		t.Fatalf("converted window lost messages: %v", err)
	}
}

func TestRustStorePrunesGoActivityPayload(t *testing.T) {
	f := newSavedTranscript(t, 1)
	output := strings.Repeat("0123456789abcdef", 64)
	f.activities[0]["output"] = output
	f.save(t)
	original := f.output(t, 10, 20)
	if original.Content != output[10:30] || original.Complete || original.TotalBytes != uint64(len(output)) {
		t.Fatalf("original range: %+v", original)
	}
	if _, err := f.reader.ExecContext(t.Context(), "UPDATE sessions SET archived_at=1 WHERE id=?", transcriptTask); err != nil {
		t.Fatal(err)
	}
	_, reader, result := maintainTranscriptCopy(t, f.reader, f.ids[1])
	if !reflect.DeepEqual(original, result.Range) {
		t.Fatalf("range Go %+v Rust %+v", original, result.Range)
	}
	if result.Pruned != 1 || result.Repeated != 0 {
		t.Fatalf("pruned %+v", result)
	}
	got, err := ReadTranscriptPayload(t.Context(), reader, TranscriptPayloadRequest{SessionID: transcriptTask, EntryID: f.ids[1], Field: "output", Limit: 10})
	if err != nil || got == nil || got.Unavailable == nil || *got.Unavailable != "payload was pruned" || got.Content != "" {
		t.Fatalf("pruned range %+v: %v", got, err)
	}
	if !reflect.DeepEqual(got, result.Payload) {
		t.Fatalf("pruned Go %+v Rust %+v", got, result.Payload)
	}
	for _, pair := range []struct {
		conn   *sql.Conn
		rust   *TranscriptWindow
		pruned bool
	}{{f.reader, result.Before, false}, {reader, result.After, true}} {
		page, err := ReadTranscriptWindow(t.Context(), pair.conn, TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "latest"}})
		if err != nil || page == nil || pair.rust == nil || page.Revision != pair.rust.Revision {
			t.Fatalf("missing or mismatched windows: %v", err)
		}
		check := func(page *TranscriptWindow) []windowDescriptor {
			t.Helper()
			for _, entry := range page.Entries {
				if entry.Data.Activity["id"] == f.ids[1] {
					if entry.Data.Activity["output"] != nil {
						t.Fatal("output leaked into compact activity")
					}
					return entry.Data.Payloads
				}
			}
			t.Fatal("missing compact activity")
			return nil
		}
		descriptors, want := check(page), check(pair.rust)
		if !slices.Equal(descriptors, want) {
			t.Fatalf("descriptors Go %+v Rust %+v", descriptors, want)
		}
		if !pair.pruned && !slices.ContainsFunc(descriptors, func(d windowDescriptor) bool {
			return d.Field == "output" && d.Bytes == uint64(len(output)) && d.Available
		}) {
			t.Fatal("missing output descriptor")
		}
	}
}

func TestRustStoreArchivePolicyAndGoReload(t *testing.T) {
	// The oracle uses a cutoff of 10 and the project from taskColumns as the Boss project.
	old, recent := uint64(1), uint64(11)
	planning := `{"planFile":"plans/auth.md","idea":"Auth","label":{"key":"boss.planning_label"},"finalizedAt":1}`
	cases := []struct {
		name                 string
		archived             *uint64
		bossProject, managed bool
		plan                 *string
		pruned               bool
	}{
		{"old", &old, false, false, nil, true},
		{"recent", &recent, false, false, nil, false},
		{"active", nil, false, false, nil, false},
		{"boss", &old, true, true, nil, false},
		{"planning", &old, true, true, &planning, true},
		{"employee", &old, false, true, nil, true},
	}
	rows := make([]SessionColumns, len(cases))
	for i, c := range cases {
		row := taskColumns(fmt.Sprintf("00000000-0000-4000-8000-%012d", i+1))
		if !c.bossProject {
			row.ProjectID = "00000000-0000-4000-8000-000000000010"
		}
		row.ArchivedAt, row.BossManaged, row.Planning = c.archived, c.managed, c.plan
		rows[i] = row
	}
	original, conn, live := persistedRows(t, rows...)
	ctx := t.Context()
	output := strings.Repeat("pages of output", 8192)
	for i, row := range rows {
		before, cols, err := live.BeginSessionUpdate(ctx, row.ID)
		if err != nil {
			t.Fatal(err)
		}
		candidate := cloneSession(before)
		candidate["transcript_blocks"] = json.RawMessage(fmt.Sprintf(`[{"after_message":1,"content":{"kind":"activities","data":[
   {"id":"00000000-0000-4000-8000-%012d","kind":"reasoning","title":"Reasoning","complete":true,"reasoning":{"content":"reasoning payload","started_at_ms":0,"finished_at_ms":1}},
   {"id":"00000000-0000-4000-8000-%012d","source_id":"tool-1","kind":"tool","title":"Ran tests","detail":"first error","arguments":"{}","output":%q,"output_truncated":true,"complete":true,"file_changes":[{"path":"src/main.rs","diff":"@@ -1 +1 @@"}]}
  ]}}]`, 100+i*2, 101+i*2, output))
		if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: candidate, Columns: cols}}); err != nil {
			t.Fatal(err)
		}
	}
	stale := persistedCatalog(t, original)
	db, reader, result := maintainTranscriptCopy(t, conn)
	if result.Pruned != 3 || result.Repeated != 0 {
		t.Fatalf("pruned %d and %d on repeat", result.Pruned, result.Repeated)
	}
	catalog := persistedCatalog(t, db)
	for i, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			id := rows[i].ID
			row, err := catalog.Hydrate(ctx, id)
			if err != nil || metadataBool(row, "details_pruned") != c.pruned {
				t.Fatalf("pruned=%s: %v", row["details_pruned"], err)
			}
			var messages []struct{ Content string }
			if err := json.Unmarshal(row["messages"], &messages); err != nil || len(messages) != 2 || messages[1].Content != "still here" {
				t.Fatalf("lost messages: %v", err)
			}
			var blocks []struct {
				Content struct{ Data []sessionFields }
			}
			if err := json.Unmarshal(row["transcript_blocks"], &blocks); err != nil || len(blocks) != 1 || len(blocks[0].Content.Data) != 2 {
				t.Fatalf("missing activities: %v", err)
			}
			activities := blocks[0].Content.Data
			tool := activities[1]
			if metadataString(tool, "title") != "Ran tests" || metadataString(tool, "source_id") != "tool-1" || !metadataBool(tool, "complete") {
				t.Fatal("lost tool identity")
			}
			if !c.pruned {
				if metadataString(tool, "output") != output {
					t.Fatal("lost retained output")
				}
				return
			}
			// A stale client may save the original payloads after Rust pruned
			// the archive. Go must produce the same activity skeletons.
			full, err := stale.Hydrate(ctx, id)
			if err != nil || !strings.Contains(string(full["transcript_blocks"]), "pages of output") {
				t.Fatalf("missing pre-prune tool output: %v", err)
			}
			resaved, err := honorSavedPruning(row, full)
			if err != nil || !metadataBool(resaved, "details_pruned") {
				t.Fatalf("stale save dropped prune marker: %v", err)
			}
			var actual, expected any
			if err := json.Unmarshal(resaved["transcript_blocks"], &actual); err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(row["transcript_blocks"], &expected); err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(actual, expected) {
				t.Fatal("Go stale save disagrees with Rust archive contents")
			}
			var files []struct {
				Path string
				Diff *string
			}
			if err := json.Unmarshal(tool["file_changes"], &files); err != nil || len(files) != 1 || files[0].Path != "src/main.rs" || files[0].Diff != nil {
				t.Fatalf("unexpected file changes: %v", err)
			}
			if saveNonNull(activities[0]["reasoning"]) || saveNonNull(tool["detail"]) || saveNonNull(tool["arguments"]) || saveNonNull(tool["output"]) || metadataBool(tool, "output_truncated") {
				t.Fatal("retained pruned activity fields")
			}
			var fields, payloads int
			var data string
			if err := reader.QueryRowContext(ctx, `SELECT tool_text_fields,data,(SELECT count(*) FROM transcript_payloads WHERE session_id=?) FROM session_details WHERE session_id=?`, id, id).Scan(&fields, &data, &payloads); err != nil || fields != 0 || payloads != 0 || strings.Contains(data, "pages of output") || strings.Contains(data, "reasoning payload") || strings.Contains(data, `"messages"`) {
				t.Fatalf("stored fields %d payloads %d: %v", fields, payloads, err)
			}
		})
	}
}
