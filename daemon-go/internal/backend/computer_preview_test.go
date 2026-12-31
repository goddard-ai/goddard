package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestComputerPreviewRevision(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime(fixtureID, fixtureProject)
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	dir := t.TempDir()
	a := computerApprovals{hub: hub, task: fixtureID, runtime: fixtureProject}
	// Opaque text sentinel, matching the Rust helper's wire tests.
	const payload = `{"target":{"windowId":8589934593,"bundleId":"","appName":"Fixture","windowTitle":"","width":100,"height":80},"imageUrl":"data:image/png;base64,dGV4dA=="}`
	path := filepath.Join(dir, "preview-8589934593.json")
	write := func(s string) {
		if err := os.WriteFile(path, []byte(s), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write(payload)
	stop, err := a.watch(t.Context(), dir)
	if err != nil {
		t.Fatal(err)
	}
	stop()
	select {
	case <-sub.Messages:
		t.Fatal("stale preview")
	default:
	}
	write("{")
	stop, err = a.watch(t.Context(), dir)
	if err != nil {
		t.Fatal(err)
	}
	write(payload)
	stop()
	select {
	case msg := <-sub.Messages:
		var state struct {
			Phase   string
			Visible bool
			Target  computerPreviewTarget
		}
		if msg.Event.Kind != "computerUseUpdated" || json.Unmarshal(msg.Event.Payload, &state) != nil || state.Phase != "running" || !state.Visible || state.Target.Window == nil || *state.Target.Window != 8589934593 {
			t.Fatal("invalid preview event")
		}
	case <-time.After(time.Second):
		t.Fatal("fast tool update lost")
	}
	select {
	case <-sub.Messages:
		t.Fatal("duplicate preview")
	default:
	}
}
