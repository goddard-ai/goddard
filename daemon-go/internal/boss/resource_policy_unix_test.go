//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestSetResourcePolicy(t *testing.T) {
	root, ctx := t.TempDir(), t.Context()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(filepath.Join(root, "broker"))
	if err != nil {
		t.Fatal(err)
	}
	const request = `{"type":"setResourcePolicy","expectedRevision":0,"modelLimits":[{"provider":"openCode2","model":"test","liveLimit":0,"hardCap":3}],"host":{"native_builds":2,"resident_devices":0,"desktop_input":1}}`
	save := func(caller, raw string) (json.RawMessage, error) {
		return gate.SetResourcePolicy(ctx, db, broker, caller, json.RawMessage(raw), func() (json.RawMessage, error) {
			return json.RawMessage(`{"revision":1,"identity":{"id":"10000000-0000-4000-8000-000000000001"},"employees":[]}`), nil
		})
	}
	for _, invalid := range []string{
		strings.Replace(request, "test", "  ", 1),
		strings.Replace(request, "openCode2", "invalid", 1),
		strings.Replace(request, `"liveLimit":0`, `"liveLimit":4`, 1),
		strings.Replace(request, `"hardCap":3`, `"hardCap":null`, 1),
		strings.Replace(request, `"native_builds":2`, `"extra":2`, 1),
	} {
		if _, err = save("", invalid); err == nil {
			t.Fatalf("accepted %s", invalid)
		}
	}
	policy, err := save("", request)
	if err != nil || !strings.Contains(string(policy), `"provider":"openCode"`) {
		t.Fatalf("initial update %s: %v", policy, err)
	}
	if _, err = save("", request); err == nil || !strings.Contains(err.Error(), "revision mismatch") {
		t.Fatalf("accepted stale update: %v", err)
	}
	const remove = `{"type":"setResourcePolicy","expectedRevision":1,"modelLimits":[]}`
	if _, err = save("20000000-0000-4000-8000-000000000001", remove); err == nil {
		t.Fatal("unauthorized caller changed policy")
	}
	policy, err = save("", remove)
	if err != nil || !strings.Contains(string(policy), `"revision":2`) || strings.Contains(string(policy), "host") {
		t.Fatalf("replace: %s %v", policy, err)
	}
	current, err := broker.Policy()
	if err != nil || current.NativeBuilds != 2 || current.ResidentDevices != 0 {
		t.Fatalf("host policy: %+v %v", current, err)
	}
	state, _, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(state), `"revision":3`) {
		t.Fatalf("Boss state: %s %v", state, err)
	}

	// Simulate an unavailable host store after the SQLite commit.
	good := broker
	path := filepath.Join(root, "blocked")
	if err = os.WriteFile(path, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	broker, err = resourcebroker.New(path)
	if err != nil {
		t.Fatal(err)
	}
	changed := strings.Replace(strings.Replace(request, `"expectedRevision":0`, `"expectedRevision":2`, 1), `"native_builds":2`, `"native_builds":5`, 1)
	if _, err = save("", changed); err == nil || !strings.Contains(err.Error(), "requires reconciliation") {
		t.Fatalf("host failure: %v", err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	reopened, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	defer reopened.Close()
	persisted, _, err := ReadSnapshot(ctx, reopened)
	if err != nil {
		t.Fatal(err)
	}
	if applied, err := ReconcileHostResourcePolicy(good, persisted); err != nil || !applied {
		t.Fatalf("reconcile %v: %v", applied, err)
	}
	current, err = good.Policy()
	if err != nil || current.NativeBuilds != 5 {
		t.Fatalf("host recovery: %+v %v", current, err)
	}
}
