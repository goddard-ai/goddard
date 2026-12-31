package backend

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestStableStartRespectsSavedMemoryPause(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "memory-guard")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	if err := os.WriteFile(filepath.Join(dir, "recovery.json"), []byte(`{"`+task+`":{"paused":true,"restarted":false}}`), 0600); err != nil {
		t.Fatal(err)
	}
	m, err := storage.OpenMemoryRecovery(root)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	reached := errors.New("provider validation reached")
	b := &StableRuntimeBackend{MemoryRecovery: m, Hub: hub, Start: &StableStartConfig{
		Manager: &storage.StableRuntimeManager{}, Root: root, Credential: "fixture", Context: t.Context(), OnExit: func(string, string, RuntimePumpExit) {}, ValidateLaunch: func(string) error { return reached },
	}}
	req := transport.Request{SessionID: task, RuntimeID: runtime, Command: []byte(`{"type":"start","options":{"provider":"codex","binary":"fixture","cwd":"/fixture","mode":"ask","computerUseEnabled":false}}`)}
	if _, err = b.handleStart(t.Context(), req, task); err == nil || m.CheckAdmission(task) == nil {
		t.Fatal("agent cleared pause", err)
	}
	for _, reattach := range []bool{false, true} {
		if _, err = b.startRuntime(t.Context(), task, runtime, storage.StableAdmissionOptions{}, reattach); err == nil || !strings.Contains(err.Error(), "paused by the memory guard") {
			t.Fatal(reattach, err)
		}
	}
	if _, err = b.handleStart(t.Context(), req, ""); !errors.Is(err, reached) || m.CheckAdmission(task) != nil {
		t.Fatal("human start failed to clear pause", err)
	}
}
