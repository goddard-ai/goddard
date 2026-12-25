package storage

import (
	"database/sql"
	"encoding/json"
	"fmt"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"unicode/utf8"
)

const transcriptTask = "00000000-0000-4000-8000-000000000001"

type savedTranscript struct {
	root                                string
	writer                              *LiveSessions
	reader                              *sql.Conn
	messages, turns, blocks, activities []map[string]any
	ids                                 []string
}

func newSavedTranscript(t *testing.T, turns int) *savedTranscript {
	t.Helper()
	root := t.TempDir()
	path := filepath.Join(root, "app.db")
	db, conn := sqliteConn(t, path)
	if _, err := ApplyMigrations(t.Context(), conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	_, reader := sqliteConn(t, path)
	f := &savedTranscript{root: root, writer: NewLiveSessions(db), reader: reader}
	// Mirror the Rust transcript index fixture: prompt, activity, reply per turn.
	for i := 0; i < turns; i++ {
		id := func(offset int) string { return fmt.Sprintf("00000000-0000-4000-8000-%012d", 10+i*4+offset) }
		turn, user, tool, reply := id(0), id(1), id(2), id(3)
		f.ids = append(f.ids, user, tool, reply)
		f.turns = append(f.turns, map[string]any{"id": turn, "turn_count": i + 1, "status": "completed", "provider_turn_started": true, "started_at": 2*i + 1, "completed_at": 2*i + 2})
		f.messages = append(f.messages,
			map[string]any{"id": user, "turn_id": turn, "role": "user", "content": fmt.Sprintf("question %d", i), "created_at": 2*i + 1, "streaming": false},
			map[string]any{"id": reply, "turn_id": turn, "role": "assistant", "content": fmt.Sprintf("answer %d", i), "created_at": 2*i + 2, "streaming": false})
		activity := map[string]any{"id": tool, "kind": "command", "title": fmt.Sprintf("run-%d", i), "complete": true, "output": fmt.Sprintf("output text number %d with needle %d", i, i)}
		f.activities = append(f.activities, activity)
		f.blocks = append(f.blocks, map[string]any{"after_message": 2*i + 1, "turn_id": turn, "content": map[string]any{"kind": "activities", "data": []map[string]any{activity}}})
	}
	return f
}

func (f *savedTranscript) session(t *testing.T) sessionFields {
	t.Helper()
	session := sessionSaveFields(`{"id":"` + transcriptTask + `","project_id":"00000000-0000-4000-8000-000000000002","title":"task","provider":"codex","runtime_mode":"fullAccess","model":"saved-model","status":"idle","created_at":1,"updated_at":8}`)
	for key, value := range map[string]any{"messages": f.messages, "turns": f.turns, "transcript_blocks": f.blocks} {
		raw, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		session[key] = raw
	}
	return session
}

func (f *savedTranscript) save(t *testing.T) {
	t.Helper()
	saveMessageSession(t, f.root, f.writer, f.session(t))
}

func (f *savedTranscript) output(t *testing.T, offset, limit uint64) *TranscriptPayload {
	t.Helper()
	p, err := ReadTranscriptPayload(t.Context(), f.reader, TranscriptPayloadRequest{SessionID: transcriptTask, EntryID: f.ids[1], Field: "output", Offset: offset, Limit: limit})
	if err != nil || p == nil || p.Unavailable != nil {
		t.Fatalf("missing output: %+v %v", p, err)
	}
	return p
}

func TestSessionSaveRevisesSameLengthToolOutput(t *testing.T) {
	f := newSavedTranscript(t, 3)
	old, replacement := strings.Repeat("old ", 128), strings.Repeat("new ", 128)
	f.activities[0]["output"] = old
	f.save(t)
	before := f.output(t, 0, 512)
	f.activities[0]["output"] = replacement
	f.save(t)
	after := f.output(t, 0, 512)
	if before.Content != old || after.Content != replacement || after.Revision <= before.Revision {
		t.Fatalf("same-length change did not replace output at a newer revision: %d -> %d", before.Revision, after.Revision)
	}
}

func TestSavedTranscriptFindScopes(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.activities[0]["output"] = "tool says needle-in-output"
	f.messages[1]["content"] = "assistant says needle-in-message"
	f.save(t)
	for _, tc := range []struct{ scopes, want []string }{
		{nil, []string{"content", "output"}},
		{[]string{"conversation"}, []string{"content"}},
	} {
		result, err := FindTranscript(t.Context(), f.reader, TranscriptFindRequest{SessionID: transcriptTask, Query: "needle", Scopes: tc.scopes})
		if err != nil || result == nil || !result.Complete || !result.IndexComplete || result.Count != uint64(len(tc.want)) {
			t.Fatalf("scope %v: %+v %v", tc.scopes, result, err)
		}
		var fields []string
		for _, m := range result.Matches {
			fields = append(fields, m.Field)
		}
		slices.Sort(fields)
		if !slices.Equal(fields, tc.want) {
			t.Fatalf("scope %v matched %v", tc.scopes, fields)
		}
	}
}

func (f *savedTranscript) window(t *testing.T, req TranscriptWindowRequest) *TranscriptWindow {
	t.Helper()
	req.SessionID = transcriptTask
	page, err := ReadTranscriptWindow(t.Context(), f.reader, req)
	if err != nil || page == nil {
		t.Fatalf("read %s: %v", req.Target.Kind, err)
	}
	return page
}

func TestSavedTranscriptPromptNavigation(t *testing.T) {
	f := newSavedTranscript(t, 3)
	f.messages[0]["content"] = strings.Repeat("large prompt ", 10000)
	const hidden = "00000000-0000-4000-8000-000000000030"
	f.turns = append(f.turns, map[string]any{"id": hidden, "turn_count": 4, "status": "completed", "provider_turn_started": true, "started_at": 7, "completed_at": 8})
	f.messages = append(f.messages, map[string]any{"id": "00000000-0000-4000-8000-000000000031", "turn_id": hidden, "role": "user", "content": "Internal continuation", "hidden": true, "created_at": 7, "streaming": false})
	f.save(t)
	limit, budget := uint32(1), uint32(4096)
	req := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget}
	latest := f.window(t, req)
	target := f.ids[3]
	if len(latest.Entries) != 1 || latest.Entries[0].id == target {
		t.Fatal("expected one entry outside the target turn")
	}
	req.DeferNavigation = true
	if f.window(t, req).Navigation != nil {
		t.Fatal("deferred window included navigation")
	}
	req.DeferNavigation = false
	req.Target.Kind = "navigation"
	index := f.window(t, req)
	if len(index.Entries) != 0 {
		t.Fatal("navigation loaded entries")
	}
	check := func(page *TranscriptWindow) {
		t.Helper()
		if page.Navigation == nil {
			t.Fatal("missing navigation")
		}
		var ids []string
		for _, entry := range *page.Navigation {
			ids = append(ids, entry.MessageID)
			if utf8.RuneCountInString(entry.Prompt) > 400 {
				t.Fatal("unbounded prompt")
			}
		}
		if !slices.Equal(ids, []string{f.ids[0], f.ids[3], f.ids[6]}) {
			t.Fatalf("visible prompts: %v", ids)
		}
	}
	check(index)
	limit = 4
	req.Target = TranscriptWindowTarget{Kind: "around", EntryID: &target}
	around := f.window(t, req)
	if !slices.ContainsFunc(around.Entries, func(e windowEntry) bool { return e.id == target }) {
		t.Fatal("target prompt absent")
	}
	check(around)
	tail := latest.Entries[0]
	req.Target = TranscriptWindowTarget{Kind: "before", Cursor: &TranscriptCursor{Seq: tail.Seq, EntryID: tail.id}}
	if p := f.window(t, req); p.InvalidCursor || p.Navigation != nil {
		t.Fatal("ordinary page should reuse navigation")
	}
}

func TestLatestOversizedMessageKeepsPreviousCursor(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.messages[1]["content"] = strings.Repeat("🙂\\\"", 12000)
	f.save(t)
	limit, budget := uint32(10), uint32(4096)
	request := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true}
	latest := f.window(t, request)
	if len(latest.Entries) != 1 || latest.Entries[0].id != f.ids[2] || !latest.HasMoreBefore || latest.Previous == nil || latest.Previous.EntryID != f.ids[2] {
		t.Fatal("latest window lost the oversized tail or its previous cursor")
	}
	request.Target = TranscriptWindowTarget{Kind: "before", Cursor: latest.Previous}
	previous := f.window(t, request)
	if previous.InvalidCursor || len(previous.Entries) == 0 || previous.Entries[len(previous.Entries)-1].id != f.ids[1] {
		t.Fatal("previous page skipped the preceding activity")
	}
}

func TestOversizedMessageRemainsReachableFromEveryPageDirection(t *testing.T) {
	f := newSavedTranscript(t, 2)
	content := strings.Repeat("🙂\\\"", 12000)
	f.messages[2]["content"] = content
	f.save(t)
	turn := f.turns[1]["id"].(string)
	for _, target := range []TranscriptWindowTarget{
		{Kind: "before", Cursor: &TranscriptCursor{Seq: 4, EntryID: f.ids[4]}},
		{Kind: "after", Cursor: &TranscriptCursor{Seq: 2, EntryID: f.ids[2]}},
		{Kind: "turn", TurnID: &turn},
	} {
		t.Run(target.Kind, func(t *testing.T) {
			limit, budget := uint32(1), uint32(4096)
			page := f.window(t, TranscriptWindowRequest{Target: target, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
			if page.InvalidCursor || len(page.Entries) != 1 || page.Entries[0].id != f.ids[3] {
				t.Fatal("page lost its oversized entry")
			}
			entry := page.Entries[0]
			encoded, err := json.Marshal(entry)
			if err != nil || len(encoded)+2 > int(budget) {
				t.Fatalf("entry exceeded the page budget: %d %v", len(encoded)+2, err)
			}
			prefix, ok := entry.Data.Message["content"].(string)
			if !ok || !utf8.ValidString(prefix) || !strings.HasPrefix(content, prefix) {
				t.Fatal("invalid inline content")
			}
			recovered := prefix
			for chunk := 0; chunk < 4 && len(recovered) < len(content); chunk++ {
				rest, err := ReadTranscriptPayload(t.Context(), f.reader, TranscriptPayloadRequest{SessionID: transcriptTask, EntryID: f.ids[3], Field: "content", ExpectedRevision: &entry.Revision, Offset: uint64(len(recovered)), Limit: 65536})
				if err != nil || rest == nil || rest.Stale || rest.Unavailable != nil || rest.Offset != uint64(len(recovered)) || rest.Content == "" {
					t.Fatalf("could not recover the page content: %v", err)
				}
				recovered += rest.Content
			}
			if recovered != content {
				t.Fatal("range reads did not reconstruct the original content")
			}
			if page.Previous == nil || page.Next == nil || page.Previous.EntryID != f.ids[3] || page.Next.EntryID != f.ids[3] {
				t.Fatal("continuation cursors do not point to the retained entry")
			}
		})
	}
	limit, budget := uint32(2), uint32(4096)
	request := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true}
	page := f.window(t, request)
	var reverse []string
	for pages := 0; ; pages++ {
		if pages > len(f.ids) || page.InvalidCursor || len(page.Entries) == 0 {
			t.Fatal("backward paging did not make progress")
		}
		for i := len(page.Entries) - 1; i >= 0; i-- {
			reverse = append(reverse, page.Entries[i].id)
		}
		if !page.HasMoreBefore {
			break
		}
		request.Target = TranscriptWindowTarget{Kind: "before", Cursor: page.Previous}
		page = f.window(t, request)
	}
	slices.Reverse(reverse)
	if !slices.Equal(reverse, f.ids) {
		t.Fatalf("backward paging skipped or repeated entries: %v", reverse)
	}
	var forward []string
	for pages := 0; ; pages++ {
		if pages > len(f.ids) || page.InvalidCursor || len(page.Entries) == 0 {
			t.Fatal("forward paging did not make progress")
		}
		for _, entry := range page.Entries {
			forward = append(forward, entry.id)
		}
		if !page.HasMoreAfter {
			break
		}
		request.Target = TranscriptWindowTarget{Kind: "after", Cursor: page.Next}
		page = f.window(t, request)
	}
	if !slices.Equal(forward, f.ids) {
		t.Fatalf("forward paging skipped or repeated entries: %v", forward)
	}
}

func TestOversizedActivityMetadataReturnsExplicitError(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.activities[0]["title"] = strings.Repeat("large metadata ", 400)
	f.save(t)
	limit, budget := uint32(1), uint32(4096)
	_, err := ReadTranscriptWindow(t.Context(), f.reader, TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "before", Cursor: &TranscriptCursor{Seq: 2, EntryID: f.ids[2]}}, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
	if err == nil || !strings.Contains(err.Error(), "metadata exceeds the byte budget") {
		t.Fatalf("oversized activity metadata should fail explicitly: %v", err)
	}
}

func TestSavedTranscriptLatestWindow(t *testing.T) {
	f := newSavedTranscript(t, 3)
	f.save(t)
	limit := uint32(4)
	req := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit}
	latest := f.window(t, req)
	if latest.InvalidCursor || !latest.HasMoreBefore || latest.HasMoreAfter || latest.EntryCount != 9 || len(latest.Entries) == 0 || len(latest.Entries) > 4 || latest.Previous == nil {
		t.Fatal("expected up to four tail entries with a backward cursor")
	}
	start := len(f.ids) - len(latest.Entries)
	for i, e := range latest.Entries {
		if e.Seq != int64(start+i) || e.id != f.ids[start+i] {
			t.Fatalf("unexpected tail entry %d: %s", e.Seq, e.id)
		}
	}
	req.Target = TranscriptWindowTarget{Kind: "before", Cursor: latest.Previous}
	before := f.window(t, req)
	if before.InvalidCursor || len(before.Entries) == 0 || before.Entries[len(before.Entries)-1].Seq >= latest.Entries[0].Seq {
		t.Fatal("backward cursor failed to return older entries")
	}
	req.Target.Cursor = &TranscriptCursor{Seq: 0, EntryID: latest.Entries[0].id}
	if !f.window(t, req).InvalidCursor {
		t.Fatal("accepted mismatched sequence and entry ID")
	}
	req.Target = TranscriptWindowTarget{Kind: "latest"}
	req.KnownRevision = &latest.Revision
	if !f.window(t, req).Unchanged {
		t.Fatal("same revision returned changed window")
	}
}

func TestSavedTranscriptContinuationCursors(t *testing.T) {
	f := newSavedTranscript(t, 3)
	for _, m := range f.messages {
		m["content"] = strings.Repeat("response text ", 150)
	}
	f.save(t)
	for _, limit := range []uint32{2, 4} {
		for _, budget := range []uint32{4096, ^uint32(0)} {
			t.Run(fmt.Sprintf("%d-entries-%d-bytes", limit, budget), func(t *testing.T) {
				req := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget}
				page := f.window(t, req)
				if limit == 4 && budget == 4096 && len(page.Entries) >= 3 {
					t.Fatal("byte limit did not trim the page")
				}
				for _, direction := range []string{"before", "after"} {
					var ids []string
					for {
						if page.InvalidCursor || len(page.Entries) == 0 || len(ids)+len(page.Entries) > len(f.ids) {
							t.Fatalf("%s traversal stopped making progress", direction)
						}
						var batch []string
						for _, entry := range page.Entries {
							batch = append(batch, entry.id)
						}
						more, cursor := page.HasMoreAfter, page.Next
						if direction == "before" {
							more, cursor = page.HasMoreBefore, page.Previous
							ids = append(batch, ids...)
						} else {
							ids = append(ids, batch...)
						}
						if more != (cursor != nil) {
							t.Fatalf("%s continuation disagrees with page flags", direction)
						}
						if !more {
							break
						}
						req.Target = TranscriptWindowTarget{Kind: direction, Cursor: cursor}
						page = f.window(t, req)
					}
					if !slices.Equal(ids, f.ids) {
						t.Fatalf("%s traversal: %v, want %v", direction, ids, f.ids)
					}
				}
			})
		}
	}
}

func TestSavedTranscriptLazyOutputRange(t *testing.T) {
	f := newSavedTranscript(t, 1)
	output := strings.Repeat("0123456789abcdef", 64)
	f.activities[0]["output"] = output
	f.save(t)
	page := f.window(t, TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}})
	i := slices.IndexFunc(page.Entries, func(e windowEntry) bool { return e.id == f.ids[1] })
	if i < 0 {
		t.Fatal("activity missing")
	}
	data := page.Entries[i].Data
	if data.Activity == nil || data.Activity["output"] != nil {
		t.Fatal("expected compact activity without output")
	}
	if !slices.ContainsFunc(data.Payloads, func(d windowDescriptor) bool {
		return d.Field == "output" && d.Bytes == uint64(len(output)) && d.Available
	}) {
		t.Fatal("missing output descriptor")
	}
	p := f.output(t, 10, 20)
	if p.Content != output[10:30] || p.TotalBytes != uint64(len(output)) || p.Complete {
		t.Fatalf("wrong range: %+v", p)
	}
}

func TestSavedTranscriptCatalogOnlyEdit(t *testing.T) {
	f := newSavedTranscript(t, 3)
	f.save(t)
	limit, budget := uint32(2), uint32(64*1024)
	req := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget}
	first := f.window(t, req)
	if len(first.Entries) != 2 || !first.HasMoreBefore || metadataString(first.SessionHeader, "runtime_mode") != "fullAccess" || metadataString(first.SessionHeader, "model") != "saved-model" {
		t.Fatal("initial settings missing from tail window")
	}
	for _, key := range []string{"messages", "turns", "transcript_blocks"} {
		if string(first.SessionHeader[key]) != "[]" {
			t.Fatalf("expected empty %s in header", key)
		}
	}
	db, _ := sqliteConn(t, filepath.Join(f.root, "app.db"))
	cold, err := LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	session, err := cold.Get(transcriptTask)
	if err != nil || session == nil {
		t.Fatalf("get session: %v", err)
	}
	list := cloneSession(session)
	list["runtime_mode"] = json.RawMessage(`"autoAcceptEdits"`)
	list["model"] = json.RawMessage(`"new-model"`)
	saveMessageSession(t, f.root, cold, list)
	req.KnownRevision = &first.Revision
	next := f.window(t, req)
	if !next.Unchanged || len(next.Entries) != 0 || metadataString(next.SessionHeader, "runtime_mode") != "autoAcceptEdits" || metadataString(next.SessionHeader, "model") != "new-model" {
		t.Fatalf("catalog edit: unchanged=%v entries=%d mode=%s model=%s", next.Unchanged, len(next.Entries), next.SessionHeader["runtime_mode"], next.SessionHeader["model"])
	}
	restored, err := cold.Hydrate(t.Context(), transcriptTask)
	if err != nil {
		t.Fatal(err)
	}
	if messages, err := savedObjects(restored, "messages"); err != nil || len(messages) != 6 {
		t.Fatalf("restored %d messages: %v", len(messages), err)
	}
}

func TestSavedTranscriptFlushOnlyRequestedSession(t *testing.T) {
	f := newSavedTranscript(t, 3)
	f.save(t)
	const other = "00000000-0000-4000-8000-000000000040"
	saveMessageSession(t, f.root, f.writer, sessionSaveFields(`{"id":"`+other+`","project_id":"00000000-0000-4000-8000-000000000002","title":"other","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":8,"turns":[],"transcript_blocks":[],"messages":[{"id":"00000000-0000-4000-8000-000000000041","role":"assistant","content":"answer 2","created_at":1,"streaming":false}]}`))
	req := TranscriptWindowRequest{Target: TranscriptWindowTarget{Kind: "latest"}}
	old := f.window(t, req)
	stage := func(id, key string, value json.RawMessage) {
		t.Helper()
		session, columns, err := f.writer.BeginSessionUpdate(t.Context(), id)
		if err != nil {
			t.Fatal(err)
		}
		updated := cloneSession(session)
		updated[key] = value
		if err := f.writer.StageSessionUpdate(session, updated, columns); err != nil {
			t.Fatal(err)
		}
	}
	stage(transcriptTask, "queued_messages", json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000042","content":"queued for first","created_at":8}]`))
	stage(other, "messages", json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000041","role":"assistant","content":"answer 2","created_at":1,"streaming":false},{"id":"00000000-0000-4000-8000-000000000043","role":"assistant","content":"second task still dirty","created_at":8,"streaming":false}]`))
	if err := f.writer.FlushSession(t.Context(), transcriptTask); err != nil {
		t.Fatal(err)
	}
	req.KnownRevision = &old.Revision
	next := f.window(t, req)
	if next.Revision <= old.Revision || len(next.QueuedMessages) != 1 || next.QueuedMessages[0]["content"] != "queued for first" {
		t.Fatal("queued update missing from new revision")
	}
	checkOther := func(want string) {
		t.Helper()
		var last string
		if err := f.reader.QueryRowContext(t.Context(), "SELECT content FROM messages WHERE session_id=? ORDER BY position DESC LIMIT 1", other).Scan(&last); err != nil || last != want {
			t.Fatalf("other task last message %q, want %q: %v", last, want, err)
		}
	}
	checkOther("answer 2")
	// A subsequent flush proves the second edit was still pending.
	if err := f.writer.FlushSession(t.Context(), other); err != nil {
		t.Fatal(err)
	}
	checkOther("second task still dirty")
}

func TestRecoveryBudgetPagesBeforeOversizedActivityMetadata(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.activities[0]["title"] = strings.Repeat("large activity ", 1200)
	f.save(t)
	budget := uint64(8192)
	latest, err := ReadTranscriptWindow(t.Context(), f.reader, TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "latest"}, DeferNavigation: true, MetadataBudget: &budget})
	if err != nil || latest == nil || len(latest.Entries) != 1 || latest.Entries[0].id != f.ids[2] || latest.Previous == nil {
		t.Fatalf("latest: %+v %v", latest, err)
	}
	before, err := ReadTranscriptWindow(t.Context(), f.reader, TranscriptWindowRequest{SessionID: transcriptTask, Target: TranscriptWindowTarget{Kind: "before", Cursor: latest.Previous}, DeferNavigation: true})
	if err != nil || before == nil || len(before.Entries) == 0 || before.Entries[len(before.Entries)-1].id != f.ids[1] {
		t.Fatalf("before: %+v %v", before, err)
	}
}
