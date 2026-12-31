//go:build darwin || linux

package boss

import (
	"context"
	"encoding/json"
	"os"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossInstructionPins(t *testing.T) {
	root, ctx := t.TempDir(), t.Context()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	const coordinator = "10000000-0000-4000-8000-000000000001"
	const employee = "10000000-0000-4000-8000-000000000002"
	const project = "10000000-0000-4000-8000-000000000003"
	initial := json.RawMessage(`{"revision":1,"sessionId":"` + coordinator + `","identity":{"id":"` + project + `"},"employees":[{"sessionId":"` + employee + `","state":"working","ticket":{"generation":1,"reservation":"10000000-0000-4000-8000-000000000004"},"identity":{"name":"Builder"},"jobTitle":"Build","supervisorId":"` + coordinator + `"}]}`)
	if _, err := SaveSnapshot(ctx, db, nil, initial); err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{coordinator, employee} {
		columns := storage.SessionColumns{ID: id, ProjectID: project, Title: "Boss", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, BossManaged: true}
		row, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(row, "detail_loaded")
		raw, _ := json.Marshal(row)
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		create, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		if err = queueAttemptTransaction(ctx, conn, func() error { return create.Write(ctx, conn) }); err != nil {
			t.Fatal(err)
		}
	}
	conn.Close()
	const message = "10000000-0000-4000-8000-000000000005"
	quote := strings.Repeat("界", 301)
	if _, err = db.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming,attachments,atoms,hidden) VALUES(?,?,0,'user',?,1,0,'[]','[]',1)`, message, coordinator, quote); err != nil {
		t.Fatal(err)
	}
	call := func(caller string, action map[string]any, ok bool) []instructionPin {
		t.Helper()
		body, _ := json.Marshal(action)
		before, rev, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		result, err := gate.InstructionPins(ctx, db, caller, body, nil)
		if (err == nil) != ok {
			t.Fatalf("pin %v success=%v: %v", action["type"], ok, err)
		}
		if !ok || action["type"] == "list" || action["type"] == "show" {
			after, next, err := ReadSnapshot(ctx, db)
			if err != nil || string(before) != string(after) || rev != next {
				t.Fatal("unexpected write", err)
			}
		}
		if !ok {
			return nil
		}
		return result.(map[string]any)["pins"].([]instructionPin)
	}
	pin := map[string]any{"type": "pin", "instruction": " Keep fixture ", "retireWhen": " cleaned "}
	call(employee, pin, false)
	call(coordinator, pin, false)
	pin["sourceSessionId"] = coordinator
	pin["sourceMessageId"] = message
	call(coordinator, pin, false)
	if _, err = db.ExecContext(ctx, "UPDATE messages SET hidden=0,sent_by_task=? WHERE id=?", employee, message); err != nil {
		t.Fatal(err)
	}
	call(coordinator, pin, false)
	if _, err = db.ExecContext(ctx, "UPDATE messages SET sent_by_task=NULL WHERE id=?", message); err != nil {
		t.Fatal(err)
	}
	// A classification arriving after the original message disappears
	// must not restore it as a candidate.
	late := func(ctx context.Context, _ string) bool {
		if _, err := db.ExecContext(ctx, "UPDATE messages SET hidden=1 WHERE id=?", message); err != nil {
			t.Fatal(err)
		}
		return true
	}
	if err = gate.CaptureInstructionCandidate(ctx, db, coordinator, message, quote, late); err == nil {
		t.Fatal("accepted hidden source")
	}
	if len(call("", map[string]any{"type": "list"}, true)) != 0 {
		t.Fatal("hidden source restored")
	}
	if _, err = db.ExecContext(ctx, "UPDATE messages SET hidden=0 WHERE id=?", message); err != nil {
		t.Fatal(err)
	}
	classify := func(context.Context, string) bool { return true }
	if err = gate.CaptureInstructionCandidate(ctx, db, coordinator, message, quote, classify); err != nil {
		t.Fatal(err)
	}
	if err = gate.CaptureInstructionCandidate(ctx, db, coordinator, message, quote, classify); err != nil {
		t.Fatal(err)
	}
	candidates := call("", map[string]any{"type": "list"}, true)
	if len(candidates) != 1 || candidates[0].State != "candidate" || candidates[0].RetireWhen != "" {
		t.Fatal("unreviewed suggestion became active")
	}
	created := call(coordinator, pin, true)[0]
	if created.ID != candidates[0].ID || created.State != "active" {
		t.Fatal("did not promote suggestion")
	}
	if !created.Source.QuoteTruncated || !strings.HasSuffix(created.Source.Quote, " […]") || created.Instruction != "Keep fixture" {
		t.Fatal("bad source")
	}
	if replay := call(coordinator, pin, true)[0]; replay.ID != created.ID || replay.Revision != 2 {
		t.Fatal("pin was duplicated")
	}
	if _, err = db.ExecContext(ctx, "DELETE FROM messages WHERE id=?", message); err != nil {
		t.Fatal(err)
	}
	if show := call("", map[string]any{"type": "show", "id": created.ID}, true)[0]; show.Source.Quote != quote || show.Source.QuoteTruncated {
		t.Fatal("full quote lost")
	}
	edit := map[string]any{"type": "edit", "id": created.ID, "expectedRevision": 2, "instruction": "new", "retireWhen": "done"}
	edit["projectId"] = employee
	call("", edit, false)
	delete(edit, "projectId")
	edit["retireOn"] = map[string]any{"type": "outcomeCompleted", "outcomeId": employee}
	call("", edit, false)
	delete(edit, "retireOn")
	if updated := call("", edit, true)[0]; updated.Revision != 3 || updated.Instruction != "new" {
		t.Fatal(updated)
	}
	call("", edit, false)
	retire := map[string]any{"type": "retire", "id": created.ID, "expectedRevision": 3, "evidence": "done", "supersededBy": created.ID}
	call("", retire, false)
	delete(retire, "supersededBy")
	for range 2 {
		if final := call("", retire, true)[0]; final.State != "retired" || final.Revision != 4 {
			t.Fatal(final)
		}
	}
	edit["expectedRevision"] = 4
	call("", edit, false)
	if len(call("", map[string]any{"type": "list"}, true)) != 0 || len(call("", map[string]any{"type": "list", "includeRetired": true}, true)) != 1 {
		t.Fatal("retired listing")
	}
	for i := range 4 {
		call("", map[string]any{"type": "pin", "instruction": strings.Repeat("界", 2000), "retireWhen": "done"}, i < 3)
	}
}

func TestBossInstructionHints(t *testing.T) {
	for prompt, want := range map[string]bool{"Please wait until release": true, "Always keep this": true, "> Never touch this": false, "~~~go\nnever do this\n~~~": false, "just do this once": false} {
		if candidateHint(prompt) != want {
			t.Fatal(prompt)
		}
	}
}
