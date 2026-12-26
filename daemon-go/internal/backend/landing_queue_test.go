package backend

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestLandingQueueSerializesRepositoryAndCancelsWaitingAlias(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	observer, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(observer)
	stranger, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(stranger)

	starts := make(chan string, 4)
	release := make(chan struct{})
	q, err := newLandingQueue(ctx, hub, func(ctx context.Context, entry *landingEntry) (json.RawMessage, error) {
		starts <- entry.request.cwd
		select {
		case <-release:
			return json.RawMessage(`{"type":"land","outcome":{"alreadyLanded":{"base":"main"}}}`), nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	defer q.close()
	enqueue := func(id, repository, cwd string) (*landingJob, *landingEntry) {
		t.Helper()
		job, entry, err := q.enqueue(id, landingRequest{repository: repository, cwd: cwd, strategy: "rebase"}, landingSource{head: "baseline"}, observer)
		if err != nil {
			t.Fatal(err)
		}
		return job, entry
	}
	expectStart := func(path string) {
		t.Helper()
		select {
		case got := <-starts:
			if got != path {
				t.Fatalf("started %q, want %q", got, path)
			}
		case <-ctx.Done():
			t.Fatal("landing did not start")
		}
	}
	_, first := enqueue("first", "repo", "/one")
	expectStart("/one")
	waiting, _ := enqueue("waiting", "repo", "/two")
	if waiting.State != "queued" || waiting.Position == nil || *waiting.Position != 1 {
		t.Fatal("second landing in one repository did not wait")
	}
	duplicate, _ := enqueue("alias", "repo", "/two")
	if duplicate.ID != waiting.ID || duplicate.QueueID != waiting.QueueID {
		t.Fatal("duplicate landing did not attach to the queued job")
	}
	_, next := enqueue("next", "repo", "/three")
	if got := q.cancelJob("alias"); got != "canceled" {
		t.Fatalf("cancel queued alias = %q", got)
	}
	if got := q.cancelJob("first"); got != "alreadyRunning" {
		t.Fatalf("cancel running job = %q", got)
	}
	_, independent := enqueue("other", "other-repo", "/other")
	expectStart("/other")
	close(release)
	expectStart("/three")
	for _, entry := range []*landingEntry{first, next, independent} {
		select {
		case <-entry.done:
		case <-ctx.Done():
			t.Fatal("landing did not finish")
		}
	}
	if got := q.cancelJob("first"); got != "alreadyFinished" {
		t.Fatalf("cancel finished job = %q", got)
	}
	select {
	case event := <-observer.Messages:
		if event.Type != "landingQueueChanged" || event.QueueID != waiting.QueueID || event.Revision == 0 {
			t.Fatal("observer received an invalid queue event")
		}
	case <-ctx.Done():
		t.Fatal("observer missed its queue event")
	}
	select {
	case <-stranger.Messages:
		t.Fatal("an unrelated connection received queue changes")
	default:
	}
}
