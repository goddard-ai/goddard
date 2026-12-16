package backend

import (
	"context"
	"encoding/json"
	"errors"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func catalogSession(id string, loaded, managed bool) map[string]json.RawMessage {
	fields := map[string]json.RawMessage{"id": json.RawMessage(`"` + id + `"`), "provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"auto"`), "provider_cursor": json.RawMessage(`null`), "messages": json.RawMessage(`[]`), "turns": json.RawMessage(`[]`)}
	if !loaded {
		fields["detail_loaded"] = json.RawMessage(`false`)
	}
	if managed {
		fields["boss_managed"] = json.RawMessage(`true`)
	}
	return fields
}
func TestCatalogFilteringAndProjection(t *testing.T) {
	ordinary := catalogSession("ordinary", true, false)
	shell := catalogSession("shell", true, true)
	queued := catalogSession("queued", true, false)
	hydrated := catalogSession("started", true, false)
	hydrated["messages"] = json.RawMessage(`[{"content":"private transcript"}]`)
	hydrated["sandboxed"] = json.RawMessage(`true`)
	hydrated["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"thread"}`)
	private := catalogSession("private", true, false)
	private["incognito"] = json.RawMessage(`true`)
	private["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"private-thread"}`)
	prepared := false
	b := &CatalogBackend{Prepare: func(context.Context) error { prepared = true; return nil }, Snapshot: func(context.Context) (CatalogSnapshot, error) {
		if !prepared {
			return CatalogSnapshot{}, errors.New("not prepared")
		}
		return CatalogSnapshot{Projects: []storage.Project{{ID: "boss"}, {ID: "project"}}, BossProjectID: "boss", Sessions: []storage.SessionListEntry{storage.ProjectLiveSession(ordinary), storage.ProjectLiveSession(shell), storage.ProjectLiveSession(queued), storage.ProjectLiveSession(hydrated), storage.ProjectLiveSession(private)}, ManagedIDs: map[string]bool{"queued": true}, Employees: map[string]EmployeeSelection{"queued": {Lifecycle: "queued", Ticket: &SelectionTicket{Provider: "claude", Model: "chosen"}}}, DefaultCWD: "/work"}, nil
	}}
	request := transport.Request{Command: json.RawMessage(`{"type":"loadTaskState"}`)}
	if _, err := b.Handle(context.Background(), request, "agent"); err == nil {
		t.Fatal("agent scope bypassed")
	}
	outcome, err := b.Handle(context.Background(), request, "")
	if err != nil {
		t.Fatal(err)
	}
	var decoded struct {
		Payload struct {
			Projects []json.RawMessage            `json:"projects"`
			Sessions []map[string]json.RawMessage `json:"sessions"`
		} `json:"payload"`
	}
	if err := json.Unmarshal(outcome, &decoded); err != nil {
		t.Fatal(err)
	}
	if len(decoded.Payload.Projects) != 1 || len(decoded.Payload.Sessions) != 4 {
		t.Fatalf("catalog %s", outcome)
	}
	queuedResult, startedResult, privateResult := decoded.Payload.Sessions[1], decoded.Payload.Sessions[2], decoded.Payload.Sessions[3]
	if string(queuedResult["provider"]) != `"claude"` || string(queuedResult["model"]) != `"chosen"` || string(startedResult["messages"]) != `[]` || string(startedResult["provider_cursor"]) != `null` || string(startedResult["environment"]) != `"sandbox"` || string(privateResult["provider_cursor"]) == `null` {
		t.Fatalf("catalog %s", outcome)
	}
	if string(hydrated["messages"]) == `[]` || string(queued["provider"]) != `"codex"` {
		t.Fatal("projection mutated live state")
	}
}

func TestCatalogRequiresMaintenanceAndPropagatesFailure(t *testing.T) {
	request := transport.Request{Command: json.RawMessage(`{"type":"loadTaskState"}`)}
	b := &CatalogBackend{}
	if _, err := b.Handle(context.Background(), request, ""); err == nil {
		t.Fatal("missing services accepted")
	}
	called := false
	b.Prepare = func(context.Context) error { return errors.New("purge failed") }
	b.Snapshot = func(context.Context) (CatalogSnapshot, error) { called = true; return CatalogSnapshot{}, nil }
	if _, err := b.Handle(context.Background(), request, ""); err == nil || called {
		t.Fatal("maintenance failure ignored")
	}
}
