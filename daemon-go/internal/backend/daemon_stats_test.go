package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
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
			Counts: func() (int, int, int) { return 1, 0, 2 },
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
