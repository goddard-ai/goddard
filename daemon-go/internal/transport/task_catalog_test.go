package transport

import (
	"context"
	"encoding/json"
	"fmt"
	"testing"
)

type catalogTestBackend struct{ outcome json.RawMessage }

func (b *catalogTestBackend) Handle(context.Context, Request, string) (json.RawMessage, error) {
	return b.outcome, nil
}

func TestTaskCatalogReconciliationNotifiesOtherClients(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	source, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(source)
	observer, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(observer)
	backend := &catalogTestBackend{}
	d := Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	ctx := withSubscription(context.Background(), source)
	const projectID = "00000000-0000-4000-8000-000000000001"
	const sessionID = "00000000-0000-4000-8000-000000000002"
	project := fmt.Sprintf(`{"id":%q,"name":"Project","path":"/work","created_at":1,"starred":false}`, projectID)
	session := fmt.Sprintf(`{"id":%q,"project_id":%q,"title":"Task","provider":"codex","status":"idle","created_at":2}`, sessionID, projectID)
	call := func(id, command, outcome string) {
		t.Helper()
		backend.outcome = json.RawMessage(outcome)
		if _, err := d.Dispatch(ctx, Request{RequestID: id, Command: json.RawMessage(command)}, Admission{Primary: true}); err != nil {
			t.Fatal(err)
		}
	}
	check := func(revision uint64) {
		t.Helper()
		select {
		case got := <-observer.Messages:
			if revision == 0 || got.Type != "taskStateChanged" || got.Revision != revision {
				t.Fatalf("unexpected observer message: %+v, want revision %d", got, revision)
			}
		default:
			if revision != 0 {
				t.Fatalf("missing revision %d", revision)
			}
		}
		select {
		case got := <-source.Messages:
			t.Fatalf("source was notified: %+v", got)
		default:
		}
	}
	load := fmt.Sprintf(`{"status":"ok","payload":{"type":"taskState","projects":[%s],"sessions":[%s]}}`, project, session)
	save := func(project, session string) (string, string) {
		return fmt.Sprintf(`{"type":"saveTaskState","projects":[%s]}`, project), fmt.Sprintf(`{"status":"ok","payload":{"type":"taskStateSaved","sessions":[%s]}}`, session)
	}
	call("load", `{"type":"loadTaskState"}`, load)
	check(0)
	// Non-catalog fields and omitted versus null optional fields do not change the list.
	unchangedProject := fmt.Sprintf(`{"id":%q,"name":"Project","path":"/work","created_at":1,"starred":true}`, projectID)
	unchangedSession := fmt.Sprintf(`{"id":%q,"project_id":%q,"title":"Task","provider":"codex","status":"idle","created_at":2,"pinned_at":null,"detail":"changed"}`, sessionID, projectID)
	command, outcome := save(unchangedProject, unchangedSession)
	call("same", command, outcome)
	check(0)
	pinned := fmt.Sprintf(`{"id":%q,"project_id":%q,"title":"Task","provider":"codex","status":"idle","created_at":2,"pinned_at":5}`, sessionID, projectID)
	command, outcome = save(project, pinned)
	call("pin", command, outcome)
	check(1)
	call("pin", command, outcome)
	check(0) // Cached retries do not broadcast.
	call("pin-again", command, outcome)
	check(0)
	renamed := fmt.Sprintf(`{"id":%q,"name":"Renamed","path":"/work","created_at":1}`, projectID)
	command, outcome = save(renamed, pinned)
	call("rename", command, outcome)
	check(2)
	remove := fmt.Sprintf(`{"type":"removeProject","projectId":%q}`, projectID)
	call("remove", remove, `{"status":"ok","payload":{"type":"ack"}}`)
	check(3)
	call("remove-again", remove, `{"status":"ok","payload":{"type":"ack"}}`)
	check(0)
	// A malformed load and failed save cannot alter the catalog.
	call("bad-load", `{"type":"loadTaskState"}`, `{"status":"ok","payload":{"type":"taskState","projects":[],"sessions":null}}`)
	command, outcome = save(project, session)
	call("failed", command, `{"status":"error","error":{"message":"failed"}}`)
	check(0)
	call("new", command, outcome)
	check(4)
}
