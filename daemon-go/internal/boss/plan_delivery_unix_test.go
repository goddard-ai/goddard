//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestApprovedPlanDelivery(t *testing.T) {
	data, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct{ State, Employee planFields }
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	state, employee := cases[0].State, cases[0].Employee
	task, err := continuityUUID(employee, "sessionId")
	if err != nil {
		t.Fatal(err)
	}
	snapshot := func() json.RawMessage {
		state["employees"], _ = json.Marshal([]planFields{employee})
		raw, err := json.Marshal(state)
		if err != nil {
			t.Fatal(err)
		}
		return raw
	}
	root := t.TempDir()
	launch := EmployeeLaunch{Runtime: "11111111-1111-4111-8111-111111111111", Workspace: t.TempDir(), Brief: "implement"}
	prepare := func(provider string) (string, *PlanDelivery, error) {
		return PrepareImplementation(root, snapshot(), task, "22222222-2222-4222-8222-222222222222", provider, launch)
	}
	if _, _, err = prepare("codex"); err == nil {
		t.Fatal("unprovisioned runtime accepted")
	}
	launch.Provisioned = true
	if _, _, err = prepare("unknown"); err == nil {
		t.Fatal("unknown adapter accepted")
	}
	employee["assignmentKind"] = json.RawMessage(`"research"`)
	if prefix, d, err := prepare("codex"); err != nil || prefix != "" || d != nil {
		t.Fatalf("research received implementation input: %v", err)
	}
	employee["assignmentKind"] = json.RawMessage(`"implementation"`)
	outside := t.TempDir()
	agent := filepath.Join(root, "agent")
	if err = os.Symlink(outside, agent); err != nil {
		t.Fatal(err)
	}
	if _, _, err = prepare("codex"); err == nil {
		t.Fatal("followed symlink")
	}
	if files, err := os.ReadDir(outside); err != nil || len(files) > 0 {
		t.Fatal("wrote outside root")
	}
	if err = os.Remove(agent); err != nil {
		t.Fatal(err)
	}
	prefix, d, err := prepare("codex")
	if err != nil {
		t.Fatal(err)
	}
	r := &d.record.Receipt
	if !strings.Contains(prefix, "Approved work\nβ\n") || r.Phase != "preparing" || r.Delivered || len(d.record.Withheld) != 1 {
		t.Fatal("missing revision or preparing receipt")
	}
	if info, err := os.Stat(r.Artifact); err != nil || info.Mode().Perm() != 0400 {
		t.Fatal("artifact not read-only")
	}
	launch.Brief = "replacement"
	if _, _, err = prepare("codex"); err == nil {
		t.Fatal("unconfirmed assignment overwritten")
	}
	follow := func() (string, error) {
		text, _, err := ImplementationFollowup(root, snapshot(), task)
		return text, err
	}
	if _, err = follow(); err == nil {
		t.Fatal("pending delivery accepted")
	}
	r.Phase, r.Delivered = "delivered", true
	d.record.Withheld = []json.RawMessage{}
	save := func() {
		if err := d.save(false); err != nil {
			t.Fatal(err)
		}
	}
	save()
	if _, err = follow(); err == nil {
		t.Fatal("disk receipt alone authorized followup")
	}
	ready := d.deliveredReadiness()
	employee["planReadiness"], _ = json.Marshal(ready)
	if text, err := follow(); err != nil || !strings.Contains(text, r.Artifact) || strings.Contains(text, d.content) {
		t.Fatalf("invalid reread instructions: %v", err)
	}
	ready.Phase = "blocked"
	employee["planReadiness"], _ = json.Marshal(ready)
	if _, err = follow(); err == nil {
		t.Fatal("blocked attempt accepted")
	}
	employee["planReadiness"], _ = json.Marshal(d.deliveredReadiness())
	r.Sections[0] = "altered"
	save()
	if _, err = follow(); err == nil {
		t.Fatal("altered digest accepted")
	}
	r.Sections = sectionDigests(d.content)
	save()
	if err = os.Chmod(r.Artifact, 0600); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(r.Artifact, []byte("changed"), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err = follow(); err == nil {
		t.Fatal("changed artifact accepted")
	}
	original := employee["planBinding"]
	delete(employee, "planBinding")
	if _, err = follow(); err == nil {
		t.Fatal("required plan silently dropped after binding loss")
	}
	employee["planBinding"] = original
	reason := "plan integrity failure: employee report"
	r.Phase, r.Failure = "blocked", &reason
	save()
	if _, _, err = prepare("codex"); err == nil {
		t.Fatal("blocked runtime reused")
	}
	launch.Runtime = "33333333-3333-4333-8333-333333333333"
	fresh, retry, err := prepare("codex")
	if err != nil || retry.record.Receipt.Attempt == r.Attempt || !strings.Contains(fresh, d.content) || retry.Verify() != nil {
		t.Fatal("fresh runtime failed to redeliver approved revision", err)
	}

}
