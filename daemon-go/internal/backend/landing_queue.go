package backend

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"sort"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const landingRetention = 30 * time.Minute

type landingJob struct {
	ID       string          `json:"id"`
	Sequence uint64          `json:"sequence"`
	QueueID  string          `json:"queueId"`
	TaskID   *string         `json:"taskId"`
	CWD      string          `json:"cwd"`
	Kind     string          `json:"kind"`
	Base     *string         `json:"base"`
	Strategy string          `json:"strategy"`
	State    string          `json:"state"`
	Position *int            `json:"position"`
	Result   json.RawMessage `json:"result"`
}

type landingRequest struct {
	repository, cwd, task, base, strategy string
	hasBase                               bool
	submission                            bool
	projectID, projectPath, recordedBase  string
}

type landingSource struct{ head, branch string }

type landingEntry struct {
	request  landingRequest
	source   landingSource
	job      landingJob
	done     chan struct{}
	finished time.Time
}

type landingAlias struct {
	id      string
	request landingRequest
}

type landingQueue struct {
	ctx      context.Context
	cancel   context.CancelFunc
	workers  sync.WaitGroup
	hub      *transport.Hub
	execute  func(context.Context, *landingEntry) (json.RawMessage, error)
	mu       sync.Mutex
	wake     *sync.Cond
	epoch    string
	revision uint64
	closed   bool
	repos    map[string]string
	entries  map[string]*landingEntry
	aliases  map[string]landingAlias
	pending  []string
	active   map[string]bool
	observed map[string]map[*transport.Subscription]time.Time
}

func newLandingQueue(ctx context.Context, hub *transport.Hub, execute func(context.Context, *landingEntry) (json.RawMessage, error)) (*landingQueue, error) {
	epoch, err := runtimeUUID()
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(ctx)
	q := &landingQueue{
		ctx: ctx, cancel: cancel, hub: hub, execute: execute, epoch: epoch,
		repos: make(map[string]string), entries: make(map[string]*landingEntry), aliases: make(map[string]landingAlias),
		active: make(map[string]bool), observed: make(map[string]map[*transport.Subscription]time.Time),
	}
	q.wake = sync.NewCond(&q.mu)
	for range 4 {
		q.workers.Add(1)
		go q.work()
	}
	return q, nil
}

func (q *landingQueue) close() {
	q.mu.Lock()
	q.closed = true
	q.cancel()
	q.wake.Broadcast()
	q.mu.Unlock()
	q.workers.Wait()
}

func (q *landingQueue) queueForRepository(repository string) (string, error) {
	if id := q.repos[repository]; id != "" {
		return id, nil
	}
	id, err := runtimeUUID()
	if err == nil {
		q.repos[repository] = id
	}
	return id, err
}

func (q *landingQueue) observe(queue string, sub *transport.Subscription) {
	if sub == nil {
		return
	}
	if _, exists := q.observed[queue][sub]; !exists {
		count := 0
		var oldest time.Time
		var oldestQueue string
		var oldestSub *transport.Subscription
		for id, subscribers := range q.observed {
			count += len(subscribers)
			for observer, at := range subscribers {
				if oldestSub == nil || at.Before(oldest) {
					oldest, oldestQueue, oldestSub = at, id, observer
				}
			}
		}
		if count >= 1024 {
			delete(q.observed[oldestQueue], oldestSub)
		}
	}
	if q.observed[queue] == nil {
		q.observed[queue] = make(map[*transport.Subscription]time.Time)
	}
	q.observed[queue][sub] = time.Now()
}

func (q *landingQueue) changed(queue string) {
	q.revision++
	for sub := range q.observed[queue] {
		if !q.hub.SendLandingQueueChanged(sub, queue, q.revision) {
			delete(q.observed[queue], sub)
		}
	}
	q.wake.Broadcast()
}

func (q *landingQueue) prune() {
	var finished []*landingEntry
	for id, entry := range q.entries {
		if entry.finished.IsZero() {
			continue
		}
		if time.Since(entry.finished) >= landingRetention {
			delete(q.entries, id)
		} else {
			finished = append(finished, entry)
		}
	}
	sort.Slice(finished, func(i, j int) bool { return finished[i].finished.After(finished[j].finished) })
	for i := 128; i < len(finished); i++ {
		delete(q.entries, finished[i].job.ID)
	}
	for id, alias := range q.aliases {
		if q.entries[alias.id] == nil {
			delete(q.aliases, id)
		}
	}
	used := make(map[string]bool)
	for _, entry := range q.entries {
		used[entry.job.QueueID] = true
	}
	for queue, subscribers := range q.observed {
		for sub, at := range subscribers {
			if time.Since(at) >= landingRetention {
				delete(subscribers, sub)
			}
		}
		if len(subscribers) == 0 {
			delete(q.observed, queue)
		} else {
			used[queue] = true
		}
	}
	for repo, queue := range q.repos {
		if !used[queue] {
			delete(q.repos, repo)
		}
	}
}

func (q *landingQueue) entry(id string) *landingEntry {
	if alias, ok := q.aliases[id]; ok {
		id = alias.id
	}
	return q.entries[id]
}

func (q *landingQueue) job(entry *landingEntry, withResult bool) *landingJob {
	if entry == nil {
		return nil
	}
	job := entry.job
	if !withResult {
		job.Result = nil
	}
	if job.State == "queued" {
		position := 0
		for _, waiting := range q.pending {
			if q.entries[waiting].job.QueueID == job.QueueID {
				position++
			}
			if waiting == job.ID {
				job.Position = &position
				break
			}
		}
	}
	return &job
}

func (q *landingQueue) enqueue(id string, request landingRequest, source landingSource, sub *transport.Subscription) (*landingJob, *landingEntry, error) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.closed || q.ctx.Err() != nil {
		return nil, nil, errors.New("landing queue is closed")
	}
	q.prune()
	if existing := q.entry(id); existing != nil {
		stored := existing.request
		if alias, ok := q.aliases[id]; ok {
			stored = alias.request
		}
		if stored != request {
			return nil, nil, errors.New("landing ID was already used for different inputs")
		}
		q.observe(existing.job.QueueID, sub)
		return q.job(existing, true), existing, nil
	}
	for _, entry := range q.entries {
		other := entry.request
		other.task = request.task
		if request.submission || other != request || (entry.job.State != "running" && (entry.job.State != "queued" || entry.source != source)) {
			continue
		}
		if len(q.aliases) >= 2048 {
			return nil, nil, errors.New("too many landing aliases; wait for existing jobs to expire")
		}
		q.aliases[id] = landingAlias{entry.job.ID, request}
		q.observe(entry.job.QueueID, sub)
		return q.job(entry, true), entry, nil
	}
	if len(q.pending)+len(q.active) >= 256 {
		return nil, nil, errors.New("landing queue is full; retry after a landing finishes")
	}
	queue, err := q.queueForRepository(request.repository)
	if err != nil {
		return nil, nil, err
	}
	job := landingJob{ID: id, Sequence: q.revision + 1, QueueID: queue, CWD: request.cwd, Kind: "land", Strategy: request.strategy, State: "queued"}
	if request.submission {
		job.Kind = "submit"
	}
	if request.task != "" {
		job.TaskID = &request.task
	}
	if request.hasBase {
		job.Base = &request.base
	}
	entry := &landingEntry{request: request, source: source, job: job, done: make(chan struct{})}
	q.entries[id] = entry
	q.pending = append(q.pending, id)
	q.observe(queue, sub)
	q.changed(queue)
	return q.job(entry, true), entry, nil
}

func (q *landingQueue) cancelJob(id string) string {
	q.mu.Lock()
	defer q.mu.Unlock()
	entry := q.entry(id)
	if entry == nil {
		return "notFound"
	}
	switch entry.job.State {
	case "running":
		return "alreadyRunning"
	case "finished":
		return "alreadyFinished"
	case "queued":
		entry.job.State = "canceled"
		entry.finished = time.Now()
		q.pending = slices.DeleteFunc(q.pending, func(id string) bool { return id == entry.job.ID })
		close(entry.done)
		q.changed(entry.job.QueueID)
	}
	return "canceled"
}

func (q *landingQueue) work() {
	defer q.workers.Done()
	for {
		q.mu.Lock()
		var entry *landingEntry
		for entry == nil && !q.closed && q.ctx.Err() == nil {
			index := slices.IndexFunc(q.pending, func(id string) bool { return !q.active[q.entries[id].job.QueueID] })
			if index < 0 {
				q.wake.Wait()
				continue
			}
			entry = q.entries[q.pending[index]]
			q.pending = slices.Delete(q.pending, index, index+1)
		}
		if entry == nil {
			q.mu.Unlock()
			return
		}
		queue := entry.job.QueueID
		q.active[queue] = true
		entry.job.State = "running"
		q.changed(queue)
		q.mu.Unlock()

		result, err := q.execute(q.ctx, entry)
		if err != nil {
			result, _ = json.Marshal(map[string]string{"type": "failed", "message": err.Error()})
		}
		q.mu.Lock()
		entry.job.State, entry.job.Result, entry.finished = "finished", result, time.Now()
		delete(q.active, queue)
		close(entry.done)
		q.changed(queue)
		q.mu.Unlock()
	}
}
