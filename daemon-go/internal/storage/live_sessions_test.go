package storage

import (
	"context"
	"encoding/json"
	"errors"
	"testing"
	"time"
)

const liveTestID = "00000000-0000-4000-8000-000000000001"

func liveFixture(title string, loaded bool) sessionFields {
	fields := sessionFields{"id": json.RawMessage(`"` + liveTestID + `"`), "provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"auto"`), "title": json.RawMessage(`"` + title + `"`), "messages": json.RawMessage(`[]`), "turns": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`), "provider_cursor": json.RawMessage(`null`)}
	if !loaded {
		fields["detail_loaded"] = json.RawMessage(`false`)
	}
	return fields
}

func TestLiveSessionHydrationRaces(t *testing.T) {
	for _, tc := range []struct {
		name       string
		update     func(*LiveSessions) error
		wantTitle  string
		wantStored bool
	}{
		{"merge newer skeleton", func(s *LiveSessions) error { return s.Put(liveFixture("new title", false)) }, `"new title"`, true},
		{"keep already hydrated state", func(s *LiveSessions) error { return s.Put(liveFixture("live detail", true)) }, `"live detail"`, true},
		{"do not resurrect removed task", func(s *LiveSessions) error { return s.Remove(liveTestID) }, `"old title"`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := NewLiveSessions(nil)
			if err := s.Put(liveFixture("old title", false)); err != nil {
				t.Fatal(err)
			}
			started := make(chan struct{})
			release := make(chan struct{})
			s.read = func(_ context.Context, snapshot sessionFields) (sessionFields, error) {
				close(started)
				<-release
				delete(snapshot, "detail_loaded")
				snapshot["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000002","role":"user","content":"stored","turn_id":null,"created_at":1,"streaming":false}]`)
				return snapshot, nil
			}
			type response struct {
				session sessionFields
				err     error
			}
			done := make(chan response, 1)
			go func() { session, err := s.Hydrate(context.Background(), liveTestID); done <- response{session, err} }()
			select {
			case <-started:
			case <-time.After(5 * time.Second):
				t.Fatal("hydration did not start")
			}
			updated := make(chan error, 1)
			go func() { updated <- tc.update(s) }()
			select {
			case err := <-updated:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(5 * time.Second):
				close(release)
				t.Fatal("storage read held state lock")
			}
			close(release)
			result := <-done
			if result.err != nil || string(result.session["title"]) != tc.wantTitle {
				t.Fatalf("result=%s error=%v", result.session["title"], result.err)
			}
			stored, err := s.Get(liveTestID)
			if err != nil || (stored != nil) != tc.wantStored {
				t.Fatalf("stored=%v error=%v", stored, err)
			}
			if tc.name == "merge newer skeleton" && string(result.session["messages"]) == "[]" {
				t.Fatal("stored transcript was not merged")
			}
			if tc.name == "keep already hydrated state" && string(result.session["messages"]) != "[]" {
				t.Fatal("stale storage replaced live detail")
			}
		})
	}
}

func TestLiveSessionHydrationErrorPreservesSkeleton(t *testing.T) {
	s := NewLiveSessions(nil)
	if err := s.Put(liveFixture("task", false)); err != nil {
		t.Fatal(err)
	}
	s.read = func(context.Context, sessionFields) (sessionFields, error) { return nil, errors.New("read failed") }
	if _, err := s.Hydrate(context.Background(), liveTestID); err == nil {
		t.Fatal("expected read failure")
	}
	snapshot, err := s.Get(liveTestID)
	if err != nil || string(snapshot["detail_loaded"]) != "false" {
		t.Fatalf("snapshot=%v error=%v", snapshot, err)
	}
}
