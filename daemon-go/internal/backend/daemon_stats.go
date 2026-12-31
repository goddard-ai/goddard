package backend

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const statsFileCap = 16 << 20

type daemonStatsSample struct {
	At            int64                                  `json:"at"`
	ProbeDeferred bool                                   `json:"probeDeferred"`
	DaemonRSS     *uint64                                `json:"daemonRssMb"`
	ChildrenRSS   *uint64                                `json:"childrenRssMb"`
	Runtimes      int                                    `json:"runtimes"`
	Terminals     int                                    `json:"terminals"`
	Children      []daemonStatsChild                     `json:"children"`
	SessionsTotal int                                    `json:"sessionsTotal"`
	Sessions      []storage.SessionSample                `json:"sessions"`
	Subprocesses  map[string]subprocess.Sample           `json:"subprocesses"`
	RequestPools  map[string]transport.RequestPoolSample `json:"requestPools"`
}

type daemonStatsChild struct {
	PID       int    `json:"pid"`
	Name      string `json:"name"`
	RSS       uint64 `json:"rssMb"`
	Processes int    `json:"processes"`
	Kind      string `json:"kind"`
}

type DaemonStatsBackend struct {
	Pools            *transport.RequestPools
	Fallback         transport.RequestBackend
	Runtime          *StableRuntimeBackend
	TryTerminalCount func() (int, bool)
	Report           func(error)

	path          string
	boot          string
	mu            sync.RWMutex
	current       *daemonStatsSample
	previous      json.RawMessage
	previousClean bool
}

// StartDaemonStats loads Rust-compatible crash history and publishes the
// first sample before readiness. Stop it before releasing data directory ownership.
func StartDaemonStats(ctx context.Context, root string, b *DaemonStatsBackend) func(clean bool) {
	b.path = filepath.Join(root, "daemon-stats.jsonl")
	var id [16]byte
	rand.Read(id[:])
	b.boot = hex.EncodeToString(id[:])
	raw, err := readStatsTail(b.path, statsFileCap)
	if err == nil {
		line := bytes.TrimRight(raw, "\n")
		line = line[bytes.LastIndexByte(line, '\n')+1:]
		var fields map[string]json.RawMessage
		if json.Unmarshal(line, &fields) == nil && len(fields["boot"]) != 0 && len(fields["at"]) != 0 {
			_ = json.Unmarshal(fields["shutdown"], &b.previousClean)
			for _, key := range []string{"boot", "shutdown", "persistence", "sessions_omitted"} {
				delete(fields, key)
			}
			b.previous, _ = json.Marshal(fields)
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		b.Report(err)
	}
	b.sample(ctx, false)
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		ticker := time.NewTicker(time.Minute)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				b.sample(ctx, false)
			}
		}
	}()
	return func(clean bool) {
		cancel()
		<-done
		if clean {
			b.sample(context.Background(), true)
		}
	}
}

func (b *DaemonStatsBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	if string(fields["type"]) != `"getDaemonStats"` || agent != "" {
		return b.Fallback.Handle(ctx, request, agent)
	}
	b.mu.RLock()
	current := b.current
	b.mu.RUnlock()
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "daemonStats", "current": current,
		"previousBoot": b.previous, "previousBootClean": b.previousClean,
	}})
}

func (b *DaemonStatsBackend) probe(ctx context.Context) (daemonStatsSample, bool) {
	sample := daemonStatsSample{Children: []daemonStatsChild{}, Sessions: []storage.SessionSample{}}
	r := b.Runtime
	if !r.mu.TryLock() {
		return sample, false
	}
	running := make(map[string]bool, len(r.routes))
	for id := range r.routes {
		running[id] = true
	}
	r.mu.Unlock()
	sample.Runtimes = len(running)
	terminals, ok := b.TryTerminalCount()
	if !ok {
		return sample, false
	}
	sample.Terminals = terminals
	sample.SessionsTotal, sample.Sessions, ok = r.Sessions.TrySessionSamples(running)
	if !ok {
		return sample, false
	}
	probe, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	cmd := exec.CommandContext(probe, "/bin/ps", "-ax", "-o", "pid=,ppid=,rss=,comm=")
	if raw, err := cmd.Output(); err == nil {
		sample.DaemonRSS, sample.ChildrenRSS, sample.Children = processStats(raw, os.Getpid(), cmd.Process.Pid)
	}
	return sample, true
}

func (b *DaemonStatsBackend) sample(ctx context.Context, shutdown bool) {
	sample, ok := b.probe(ctx)
	b.mu.Lock()
	if !ok {
		if b.current != nil {
			sample = *b.current
		} else {
			sample.Runtimes, sample.Terminals, sample.SessionsTotal = 0, 0, 0
			sample.Sessions = []storage.SessionSample{}
		}
		sample.ProbeDeferred = true
	}
	sample.Subprocesses = subprocess.Snapshot()
	sample.RequestPools = b.Pools.Snapshot()
	sample.At = time.Now().Unix()
	b.current = &sample
	b.mu.Unlock()
	// Retain all rows for live diagnostics, but bound each log record.
	disk := sample
	omitted := 0
	const limit = 16
	if len(sample.Sessions) > limit {
		omitted = len(sample.Sessions) - limit
		disk.Sessions = append([]storage.SessionSample(nil), sample.Sessions...)
		sort.SliceStable(disk.Sessions, func(i, j int) bool { return disk.Sessions[i].ResidentBytes > disk.Sessions[j].ResidentBytes })
		disk.Sessions = disk.Sessions[:limit]
	}
	line, err := json.Marshal(struct {
		daemonStatsSample
		Boot     string `json:"boot"`
		Shutdown bool   `json:"shutdown"`
		Omitted  int    `json:"sessions_omitted,omitempty"`
	}{disk, b.boot, shutdown, omitted})
	if err == nil {
		err = appendStats(b.path, append(line, '\n'))
	}
	if err != nil {
		b.Report(err)
	}
}

// ps reports RSS in KiB. Sum before converting to MiB so small processes
// contribute to the daemon total and to the direct child's subtree.
func processStats(raw []byte, pid, probePID int) (*uint64, *uint64, []daemonStatsChild) {
	type process struct {
		pid  int
		rss  uint64
		name string
	}
	tree := make(map[int][]process)
	var daemonRSS *uint64
	for _, line := range bytes.Split(raw, []byte{'\n'}) {
		fields := strings.Fields(string(line))
		if len(fields) < 4 {
			continue
		}
		id, pidErr := strconv.Atoi(fields[0])
		parent, parentErr := strconv.Atoi(fields[1])
		rss, rssErr := strconv.ParseUint(fields[2], 10, 64)
		if pidErr != nil || parentErr != nil || rssErr != nil || id == probePID {
			continue
		}
		if id == pid {
			value := rss / 1024
			daemonRSS = &value
			continue
		}
		tree[parent] = append(tree[parent], process{id, rss, filepath.Base(strings.Join(fields[3:], " "))})
	}
	rows := []daemonStatsChild{}
	if daemonRSS == nil {
		return nil, nil, rows
	}
	var total uint64
	for _, root := range tree[pid] {
		row := daemonStatsChild{PID: root.pid, Name: root.name, Kind: "other"}
		var rss, heaviest uint64
		stack := []process{root}
		for len(stack) > 0 {
			p := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			rss += p.rss
			row.Processes++
			if p.rss > heaviest {
				row.Name, heaviest = p.name, p.rss
			}
			stack = append(stack, tree[p.pid]...)
		}
		total += rss
		row.RSS = rss / 1024
		rows = append(rows, row)
	}
	sort.Slice(rows, func(i, j int) bool { return rows[i].PID < rows[j].PID })
	total /= 1024
	return daemonRSS, &total, rows
}

func readStatsTail(path string, limit int64) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return nil, err
	}
	offset := max(0, info.Size()-limit)
	if _, err := f.Seek(offset, io.SeekStart); err != nil {
		return nil, err
	}
	raw, err := io.ReadAll(io.LimitReader(f, limit))
	if offset > 0 {
		_, tail, _ := bytes.Cut(raw, []byte{'\n'})
		raw = tail
	}
	return raw, err
}

func appendStats(path string, line []byte) error {
	info, err := os.Stat(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if err == nil && info.Size()+int64(len(line)) > statsFileCap {
		tail, err := readStatsTail(path, statsFileCap/2)
		if err != nil {
			return err
		}
		temp, err := os.CreateTemp(filepath.Dir(path), ".daemon-stats-*")
		if err != nil {
			return err
		}
		defer os.Remove(temp.Name())
		_, writeErr := temp.Write(append(tail, line...))
		if err := errors.Join(writeErr, temp.Close()); err != nil {
			return err
		}
		return os.Rename(temp.Name(), path)
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_APPEND, 0600)
	if err != nil {
		return err
	}
	_, writeErr := f.Write(line)
	return errors.Join(writeErr, f.Close())
}
