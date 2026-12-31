package backend

import (
	"encoding/json"
	"fmt"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestDaemonStatsReadsPreviousBootAndWritesCleanMarker(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "daemon-stats.jsonl")
	previous := `{"boot":"rust","shutdown":false,"at":123,"daemonRssMb":31,"sessions_omitted":4,"persistence":[]}`
	if err := os.WriteFile(path, []byte(previous+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	start := func() (*DaemonStatsBackend, func(bool)) {
		t.Helper()
		stats := &DaemonStatsBackend{
			Runtime: statsRuntime(t, 2), TryTerminalCount: func() (int, bool) { return 0, true },
			Report: func(err error) { t.Error(err) },
		}
		return stats, StartDaemonStats(t.Context(), root, stats)
	}
	read := func(stats *DaemonStatsBackend) (bool, map[string]json.RawMessage) {
		t.Helper()
		reply, err := stats.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"getDaemonStats"}`)}, "")
		if err != nil {
			t.Fatal(err)
		}
		var decoded struct {
			Payload struct {
				PreviousBoot      map[string]json.RawMessage
				PreviousBootClean bool
			}
		}
		if err := json.Unmarshal(reply, &decoded); err != nil {
			t.Fatal(err)
		}
		return decoded.Payload.PreviousBootClean, decoded.Payload.PreviousBoot
	}
	stats, stop := start()
	clean, sample := read(stats)
	stop(true)
	if clean || string(sample["at"]) != "123" || string(sample["daemonRssMb"]) != "31" || sample["boot"] != nil || sample["persistence"] != nil {
		t.Fatalf("previous Rust boot = %v (clean=%v)", sample, clean)
	}
	stats, stop = start()
	defer stop(false)
	clean, sample = read(stats)
	if !clean || string(sample["runtimes"]) != "1" || string(sample["sessionsTotal"]) != "2" {
		t.Fatalf("previous Go boot = %v (clean=%v)", sample, clean)
	}
}

func TestDaemonStatsAttributesProcessTree(t *testing.T) {
	raw := []byte("1 0 4096 daemon\n2 1 512 guardian\n3 2 2560 /bin/provider\n4 1 512 helper\n5 1 8192 ps\n8 6 12288 unrelated\n")
	own, children, rows := processStats(raw, 1, 5)
	if own == nil || *own != 4 || children == nil || *children != 3 || len(rows) != 2 ||
		rows[0].Name != "provider" || rows[0].RSS != 3 || rows[0].Processes != 2 ||
		rows[1].Name != "helper" || rows[1].RSS != 0 {
		t.Fatalf("unexpected process attribution: own=%v children=%v rows=%+v", own, children, rows)
	}
}

func statsRuntime(t *testing.T, n int) *StableRuntimeBackend {
	t.Helper()
	runtime := &StableRuntimeBackend{Sessions: storage.NewLiveSessions(nil), routes: map[string]*stableStopRoute{}}
	for i := 0; i < n; i++ {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+1)
		if i == 0 {
			runtime.routes[id] = &stableStopRoute{}
		}
		fields := map[string]json.RawMessage{
			"id": json.RawMessage(`"` + id + `"`), "title": json.RawMessage(`"public"`), "provider": json.RawMessage(`"codex"`), "status": json.RawMessage(`"idle"`),
		}
		if i < 2 {
			fields["detail_loaded"] = json.RawMessage("false")
		} else {
			fields["messages"] = json.RawMessage(`[{"content":"sensitive` + strings.Repeat("x", i*100) + `"}]`)
			fields["transcript_blocks"] = json.RawMessage(`[{"activities":[{},{}]},{"activities":[{}]}]`)
		}
		if i == n-1 {
			fields["incognito"] = json.RawMessage("true")
			fields["title"] = json.RawMessage(`"private-title"`)
		}
		if err := runtime.Sessions.Put(fields); err != nil {
			t.Fatal(err)
		}
	}
	return runtime
}

func TestDaemonStatsBoundsDiskAndRedactsPrivateSessions(t *testing.T) {
	runtime := statsRuntime(t, 20)
	b := &DaemonStatsBackend{Runtime: runtime, TryTerminalCount: func() (int, bool) { return 3, true }, Report: func(err error) { t.Error(err) }, path: filepath.Join(t.TempDir(), "daemon-stats.jsonl")}
	b.sample(t.Context(), false)
	rows := b.current.Sessions
	if len(rows) != 19 || b.current.SessionsTotal != 20 || !rows[0].Running || rows[0].DetailLoaded || rows[1].ResidentMessages != 1 || rows[1].ResidentActivities != 3 || rows[1].Title != "public" || rows[18].Title != "" {
		t.Fatal("incorrect session projection")
	}
	raw, err := os.ReadFile(b.path)
	if err != nil {
		t.Fatal(err)
	}
	var disk struct {
		daemonStatsSample
		Omitted int `json:"sessions_omitted"`
	}
	if err = json.Unmarshal(raw, &disk); err != nil || disk.Omitted != 3 || len(disk.Sessions) != 16 || disk.Sessions[0].ID != rows[18].ID || strings.Contains(string(raw), "private-title") || strings.Contains(string(raw), "sensitive") {
		t.Fatalf("incorrect disk projection: %v", err)
	}
	runtime.mu.Lock()
	defer runtime.mu.Unlock()
	b.sample(t.Context(), false)
	if !b.current.ProbeDeferred || len(b.current.Sessions) != 19 || b.current.Terminals != 3 {
		t.Fatal("busy probe discarded prior sample")
	}
}
