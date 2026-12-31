package transport

import (
	"slices"
	"sort"
	"sync"
	"time"
)

type RequestPoolSample struct {
	Workers         int                      `json:"workers"`
	QueueCapacity   int                      `json:"queueCapacity"`
	OldestWaitingMs int64                    `json:"oldestWaitingMs"`
	Submits         uint64                   `json:"submits"`
	Queued          int                      `json:"queued"`
	Waited          uint64                   `json:"waited"`
	WaitMs          int64                    `json:"waitMs"`
	MaxWaitMs       int64                    `json:"maxWaitMs"`
	Rejected        uint64                   `json:"rejected"`
	Commands        map[string]commandSample `json:"commands"`
	Active          []requestTiming          `json:"active,omitempty"`
	RecentSlow      []requestTiming          `json:"recentSlow,omitempty"`
}

type commandSample struct {
	Submits    uint64 `json:"submits"`
	Queued     int    `json:"queued"`
	Running    int    `json:"running"`
	RunningMs  int64  `json:"runningMs"`
	Completed  uint64 `json:"completed"`
	QueueMs    int64  `json:"queueMs"`
	MaxQueueMs int64  `json:"maxQueueMs"`
	RunMs      int64  `json:"runMs"`
	MaxRunMs   int64  `json:"maxRunMs"`
	Rejected   uint64 `json:"rejected"`
}

type requestTiming struct {
	Sequence    uint64 `json:"sequence"`
	Operation   string `json:"operation"`
	AtMs        int64  `json:"atMs"`
	AdmissionMs int64  `json:"admissionMs"`
	QueueMs     int64  `json:"queueMs"`
	WorkerMs    int64  `json:"workerMs"`
	Outcome     string `json:"outcome,omitempty"`
}

type poolJob struct {
	timing                       requestTiming
	submitted, admitted, started time.Time
	bytes                        int
	timer                        *time.Timer
	run                          func() string
	reject                       func(string)
}

// RequestPools has daemon lifetime. Jobs own their worker slot until dispatch
// completes. There are no idle goroutines or per-connection worker sets.
type RequestPools struct {
	mu    sync.Mutex
	pools map[string]*requestPool
}

type requestPool struct {
	mu               sync.Mutex
	name             string
	stats            RequestPoolSample
	active           map[*poolJob]bool
	queued, deferred []*poolJob
	deferredBytes    int
	wait             time.Duration
}

func (ps *RequestPools) pool(name string) *requestPool {
	ps.mu.Lock()
	defer ps.mu.Unlock()
	if ps.pools == nil {
		ps.pools = make(map[string]*requestPool)
	}
	if p := ps.pools[name]; p != nil {
		return p
	}
	limits := requestLimits[name]
	p := &requestPool{name: name, wait: 5 * time.Second, active: make(map[*poolJob]bool), stats: RequestPoolSample{Workers: limits.workers, QueueCapacity: limits.capacity, Commands: make(map[string]commandSample)}}
	ps.pools[name] = p
	return p
}

func (p *requestPool) submit(j *poolJob) {
	p.mu.Lock()
	defer p.mu.Unlock()
	j.submitted = time.Now()
	p.stats.Submits++
	j.timing.Sequence = p.stats.Submits
	label := j.timing.Operation
	c := p.stats.Commands[label]
	c.Submits++
	p.stats.Commands[label] = c
	switch {
	case len(p.active) < p.stats.Workers:
		j.admitted = j.submitted
		p.start(j)
	case len(p.queued) < p.stats.QueueCapacity:
		j.admitted = j.submitted
		p.queued = append(p.queued, j)
	case p.stats.QueueCapacity == 0 || len(p.deferred) >= 64 || j.bytes > MaxWireMessageBytes-p.deferredBytes:
		p.reject(j)
	default:
		p.deferredBytes += j.bytes
		p.deferred = append(p.deferred, j)
		j.timer = time.AfterFunc(p.wait, func() {
			p.mu.Lock()
			defer p.mu.Unlock()
			for i, waiting := range p.deferred {
				if waiting == j {
					p.deferred = slices.Delete(p.deferred, i, i+1)
					p.deferredBytes -= j.bytes
					p.reject(j)
					return
				}
			}
		})
	}
}

func (p *requestPool) recordWait(j *poolJob, now time.Time) {
	ms := now.Sub(j.submitted).Milliseconds()
	j.timing.AdmissionMs = ms
	if ms > 0 {
		p.stats.Waited++
		p.stats.WaitMs += ms
		p.stats.MaxWaitMs = max(p.stats.MaxWaitMs, ms)
	}
}

func (p *requestPool) recent(t requestTiming) {
	if len(p.stats.RecentSlow) == 16 {
		p.stats.RecentSlow = p.stats.RecentSlow[1:]
	}
	p.stats.RecentSlow = append(p.stats.RecentSlow, t)
}

func (p *requestPool) reject(j *poolJob) {
	p.stats.Rejected++
	label := j.timing.Operation
	c := p.stats.Commands[label]
	c.Rejected++
	p.stats.Commands[label] = c
	now := time.Now()
	p.recordWait(j, now)
	j.timing.AtMs = now.UnixMilli()
	j.timing.Outcome = "admissionBusy"
	p.recent(j.timing)
	message := "daemon is busy processing requests; retry shortly"
	switch p.name {
	case "heavy":
		message = "daemon is busy with subprocess-heavy work; retry shortly"
	case "resource":
		message = "daemon is busy processing resource reservations; retry shortly"
	case "resource-cleanup":
		message = "daemon is busy releasing resource reservations; retry shortly"
	case "landing":
		message = "too many synchronous landing waiters; retry shortly"
	}
	go j.reject(message)
}

func (p *requestPool) start(j *poolJob) {
	j.started = time.Now()
	j.timing.QueueMs = j.started.Sub(j.admitted).Milliseconds()
	p.active[j] = true
	go func() {
		outcome := "panicked"
		defer func() {
			if recover() != nil {
				j.reject("daemon request handler panicked")
			}
			p.finish(j, outcome)
		}()
		outcome = j.run()
	}()
}

func (p *requestPool) finish(j *poolJob, outcome string) {
	now := time.Now()
	p.mu.Lock()
	defer p.mu.Unlock()
	delete(p.active, j)
	t := j.timing
	t.AtMs = now.UnixMilli()
	t.WorkerMs = now.Sub(j.started).Milliseconds()
	t.Outcome = outcome
	c := p.stats.Commands[t.Operation]
	c.Completed++
	c.RunMs += t.WorkerMs
	c.MaxRunMs = max(c.MaxRunMs, t.WorkerMs)
	c.QueueMs += t.QueueMs
	c.MaxQueueMs = max(c.MaxQueueMs, t.QueueMs)
	p.stats.Commands[t.Operation] = c
	if now.Sub(j.submitted) >= 250*time.Millisecond || outcome == "panicked" {
		p.recent(t)
	}
	if len(p.queued) == 0 {
		return
	}
	next := p.queued[0]
	p.queued[0] = nil
	p.queued = p.queued[1:]
	p.start(next)
	for len(p.deferred) > 0 {
		waiting := p.deferred[0]
		p.deferred[0] = nil
		p.deferred = p.deferred[1:]
		p.deferredBytes -= waiting.bytes
		waiting.timer.Stop()
		waiting.admitted = time.Now()
		if waiting.admitted.Sub(waiting.submitted) >= p.wait {
			p.reject(waiting)
			continue
		}
		p.recordWait(waiting, waiting.admitted)
		p.queued = append(p.queued, waiting)
		break
	}
}

func (ps *RequestPools) Snapshot() map[string]RequestPoolSample {
	result := map[string]RequestPoolSample{}
	if ps == nil {
		return result
	}
	ps.mu.Lock()
	defer ps.mu.Unlock()
	for name, p := range ps.pools {
		result[name] = p.snapshot()
	}
	return result
}

func (p *requestPool) snapshot() RequestPoolSample {
	p.mu.Lock()
	defer p.mu.Unlock()
	now := time.Now()
	s := p.stats
	s.Commands = make(map[string]commandSample, len(p.stats.Commands))
	for label, c := range p.stats.Commands {
		s.Commands[label] = c
	}
	s.RecentSlow = append([]requestTiming(nil), s.RecentSlow...)
	for _, queue := range [][]*poolJob{p.queued, p.deferred} {
		for _, j := range queue {
			s.Queued++
			s.OldestWaitingMs = max(s.OldestWaitingMs, now.Sub(j.submitted).Milliseconds())
			c := s.Commands[j.timing.Operation]
			c.Queued++
			s.Commands[j.timing.Operation] = c
		}
	}
	for j := range p.active {
		t := j.timing
		t.AtMs = now.UnixMilli()
		t.WorkerMs = now.Sub(j.started).Milliseconds()
		s.Active = append(s.Active, t)
		c := s.Commands[t.Operation]
		c.Running++
		c.RunningMs = max(c.RunningMs, t.WorkerMs)
		s.Commands[t.Operation] = c
	}
	sort.Slice(s.Active, func(i, j int) bool { return s.Active[i].Sequence < s.Active[j].Sequence })
	return s
}
