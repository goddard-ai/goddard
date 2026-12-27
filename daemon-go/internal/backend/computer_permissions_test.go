package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestComputerPermissionsAuthority(t *testing.T) {
	b := &CandidateSettingsBackend{Read: func() ([]byte, error) { return []byte(`{}`), nil }}
	req := transport.Request{Command: json.RawMessage(`{"type":"probeComputerPermissions","prompt":true}`)}
	if _, err := b.Handle(t.Context(), req, "agent"); err == nil || !strings.Contains(err.Error(), "user authority") {
		t.Fatal(err)
	}
	if _, err := b.Handle(t.Context(), req, ""); err == nil || !strings.Contains(err.Error(), "is not enabled") {
		t.Fatal(err)
	}
	for _, bad := range []string{`{}`, `{"prompt":null}`, `{"prompt":"true"}`} {
		req.Command = json.RawMessage(`{"type":"probeComputerPermissions","prompt":` + bad + `}`)
		if _, err := b.Handle(t.Context(), req, ""); err == nil || !strings.Contains(err.Error(), "invalid computer") {
			t.Fatal(err)
		}
	}
}

func TestComputerPermissionsHelper(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("shell fixture")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("GODDARD_AGENT_TOKEN", "fixture-must-not-forward")
	app := filepath.Join(home, "Example.app", "Contents", "MacOS", "Example")
	t.Setenv("GODDARD_APP_EXECUTABLE", app)
	bundle := filepath.Join(home, "Example.app", "Contents", "Helpers", "Example Computer Use.app")
	binary := filepath.Join(bundle, "Contents", "MacOS", "Example Computer Use")
	key := filepath.Join(bundle, helperFingerprint)
	for _, path := range []string{binary, key} {
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write := func(path, content string) {
		if err := os.WriteFile(path, []byte(content), 0700); err != nil {
			t.Fatal(err)
		}
	}
	write(key, "..")
	if _, err := installComputerHelper(t.Context(), app, home); err == nil {
		t.Fatal("accepted unsafe fingerprint")
	}
	write(key, "fixture-1")
	write(binary, `#!/bin/sh
set -eu
test -z "${GODDARD_AGENT_TOKEN:-}"
case "$1" in
 status) test "$(cat)" = '{"operation":"status"}'
 echo '{"success":true}' ;;
 request-permissions) test "$(cat)" = '{"operation":"requestPermissions"}'
 echo '{"success":true,"permissions":{"accessibility":true,"screenRecording":false}}' ;;
 *) exit 1 ;;
esac
`)
	b := &CandidateSettingsBackend{Read: func() ([]byte, error) { return []byte(`{"computer_use_experiment_enabled":true}`), nil }}
	for _, prompt := range []bool{false, true} {
		command, _ := json.Marshal(map[string]any{"type": "probeComputerPermissions", "prompt": prompt})
		reply, err := b.Handle(t.Context(), transport.Request{Command: command}, "")
		if runtime.GOOS != "darwin" {
			if err == nil || !strings.Contains(err.Error(), "Cua Driver") {
				t.Fatal(err)
			}
			reply, err = runComputerProbe(t.Context(), binary, prompt)
		}
		if err != nil {
			t.Fatal(err)
		}
		var result struct {
			Status  string
			Payload struct {
				Type        string
				Permissions computerPermissions
			}
		}
		if json.Unmarshal(reply, &result) != nil || result.Status != "ok" || result.Payload.Type != "computerPermissions" || *result.Payload.Permissions.Accessibility != prompt || *result.Payload.Permissions.ScreenRecording {
			t.Fatalf("wrong reply %s", reply)
		}
	}
	for response, want := range map[string]string{`{"success":false,"error":"denied"}`: "denied", `{"success":true,"permissions":{}}`: "invalid JSON", `{}`: "invalid JSON"} {
		write(binary, "#!/bin/sh\necho '"+response+"'\n")
		if _, err := runComputerProbe(t.Context(), binary, false); err == nil || !strings.Contains(err.Error(), want) {
			t.Fatal(response, err)
		}
	}
}
