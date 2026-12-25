//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func TestBossHostPolicyReconcilesWithoutChangingLedger(t *testing.T) {
	root := t.TempDir()
	broker, err := resourcebroker.New(root)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "state.json"), []byte(`broken`), 0600); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		state   string
		changed bool
		want    resourcebroker.ResourcePolicy
		fail    bool
	}{
		{`{}`, false, resourcebroker.ResourcePolicy{ResidentDevices: 1, NativeBuilds: 1, DesktopInput: 1}, false},
		{`{"resourcePolicy":{"host":{"resident_devices":2,"native_builds":3,"desktop_input":0}}}`, true, resourcebroker.ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3}, false},
		{`{"resourcePolicy":{"host":{"resident_devices":2,"native_builds":3,"desktop_input":0}}}`, false, resourcebroker.ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3}, false},
		{`{"resourcePolicy":{"host":{"resident_devices":2,"native_builds":3,"desktop_input":0,"extra":1}}}`, false, resourcebroker.ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3}, true},
		{`{"resourcePolicy":{"host":null}}`, false, resourcebroker.ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3}, false},
	} {
		changed, err := ReconcileHostResourcePolicy(broker, json.RawMessage(tc.state))
		if (err != nil) != tc.fail || changed != tc.changed {
			t.Fatalf("changed=%v err=%v", changed, err)
		}
		if got, err := broker.Policy(); err != nil || got != tc.want {
			t.Fatalf("policy=%+v err=%v", got, err)
		}
	}
	if raw, err := os.ReadFile(filepath.Join(root, "state.json")); err != nil || string(raw) != "broken" {
		t.Fatalf("ledger changed: %s %v", raw, err)
	}
}
