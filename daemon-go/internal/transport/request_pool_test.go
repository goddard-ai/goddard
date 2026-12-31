package transport

import (
	"encoding/json"
	"strings"
	"testing"
	"time"
)

func TestRequestPoolBoundedFIFO(t *testing.T) {
	var ps RequestPools
	p := ps.pool("file-tree")
	gate := make(chan struct{})
	started := make(chan int, 20)
	rejected := make(chan int, 20)
	submit := func(id, size int) {
		p.submit(&poolJob{timing: requestTiming{Operation: "workspace:listTree"}, bytes: size, run: func() string {
			started <- id
			<-gate
			return "ok"
		}, reject: func(string) { rejected <- id }})
	}
	for i := 0; i < 9; i++ {
		submit(i, 10)
	}
	submit(9, MaxWireMessageBytes)
	submit(10, 1)
	before := ps.Snapshot()["file-tree"]
	close(gate)
	if before.Workers != 1 || before.QueueCapacity != 8 || before.Queued != 9 || len(before.Active) != 1 || before.Rejected != 1 || before.Commands["workspace:listTree"].Submits != 11 {
		t.Fatalf("unexpected backlog %+v", before)
	}
	select {
	case id := <-rejected:
		if id != 10 {
			t.Fatal(id)
		}
	case <-time.After(time.Second):
		t.Fatal("missing busy reply")
	}
	for i := 0; i < 10; i++ {
		select {
		case id := <-started:
			if id != i {
				t.Fatalf("ran %d before %d", id, i)
			}
		case <-time.After(time.Second):
			t.Fatal("stuck in queue")
		}
	}
	deadline := time.Now().Add(time.Second)
	for time.Now().Before(deadline) {
		after := p.snapshot()
		if len(after.Active) == 0 && after.Queued == 0 && after.Commands["workspace:listTree"].Completed == 10 {
			if before.Commands["workspace:listTree"].Completed != 0 {
				t.Fatal("published snapshot mutated")
			}
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("worker slots not returned")
}

func TestRequestPoolTimeoutReleasesBudget(t *testing.T) {
	var ps RequestPools
	p := ps.pool("file-tree")
	p.wait = 20 * time.Millisecond
	gate := make(chan struct{})
	defer close(gate)
	rejected := make(chan string, 1)
	for i := 0; i < 10; i++ {
		p.submit(&poolJob{timing: requestTiming{Operation: "workspace:listTree"}, bytes: 20, run: func() string { <-gate; return "ok" }, reject: func(message string) { rejected <- message }})
	}
	select {
	case <-rejected:
	case <-time.After(time.Second):
		t.Fatal("admission did not expire")
	}
	s := p.snapshot()
	if s.Waited != 1 || s.WaitMs < 20 || s.Rejected != 1 || s.Queued != 8 || len(s.RecentSlow) != 1 || s.RecentSlow[0].Outcome != "admissionBusy" {
		t.Fatalf("timeout counters %+v", s)
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.deferredBytes != 0 || len(p.deferred) != 0 {
		t.Fatal("retained timed out request")
	}
}

func TestRequestClassLimitsDiagnosticLabels(t *testing.T) {
	for _, tc := range []struct{ kind, op, name, label string }{
		{"privateText", "", "control", "unknown"},
		{"workspace", "privateText", "heavy", "unknown"},
		{"workspace", "captureTurn", "", "workspace:captureTurn"},
		{"workspace", "landingSnapshot", "landing-control", "workspace:landingSnapshot"},
		{"boss", "finalizePlan", "", "boss"},
		{"agentAsk", "", "", "agentAsk"},
		{"agentResources", "lease_status", "resource", "agentResources:leaseStatus"},
		{"agentResources", "release", "resource-cleanup", "agentResources:release"},
		{"getDaemonStats", "", "health", "getDaemonStats"},
	} {
		tag := "type"
		if tc.kind == "agentResources" {
			tag = "action"
		}
		raw, _ := json.Marshal(map[string]any{"type": tc.kind, "operation": map[string]string{tag: tc.op}})
		name, label := requestClass(tc.kind, raw, false)
		if name != tc.name || label != tc.label || strings.Contains(label, "privateText") {
			t.Fatalf("class %s %s for %s %s", name, label, tc.kind, tc.op)
		}
	}
}

func TestResourcePoolSeparatesDeviceObservation(t *testing.T) {
	for _, resources := range []string{`{"resident_devices":1}`, `{"exclusive":["ios:fixture"]}`, `{"native_builds":1}`} {
		raw := json.RawMessage(`{"type":"agentResources","operation":{"action":"acquire","resources":` + resources + `}}`)
		want := "resource-inventory"
		if strings.Contains(resources, "native_builds") {
			want = "resource"
		}
		if name, label := requestClass("agentResources", raw, true); name != want || label != "agentResources:acquire" {
			t.Fatal(name, label)
		}
	}
}
