//go:build darwin || linux

package providerbridge

import (
	"encoding/json"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

func TestOpenCodeAgentScopedToAttachment(t *testing.T) {
	dir := t.TempDir()
	helper := filepath.Join(dir, "helper's path")
	if err := os.Mkdir(helper, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(helper, "goddard-agent"), []byte(`#!/bin/sh
test "$GODDARD_TASK_ID" = task && test "$GODDARD_RUNTIME_INGRESS" = "$1" && test -z "$GODDARD_AGENT_TOKEN" && test "$2" = 'two words'
`), 0700); err != nil {
		t.Fatal(err)
	}
	descriptor := filepath.Join(dir, "private's descriptor")
	t.Setenv("GODDARD_RUNTIME_INGRESS", descriptor)
	t.Setenv("GODDARD_TASK_ID", "task")
	t.Setenv("PATH", helper)
	t.Setenv("TMPDIR", dir)
	active := map[string]bool{}
	client := &providers.OpenCodeClient{Request: func(method, path string, body []byte, _ int64) ([]byte, bool) {
		if !strings.HasPrefix(path, "/api/experimental/session/ses_abc/instructions/entries/goddard-agent-") {
			t.Fatal("wrong session")
		}
		if method == http.MethodPut {
			var instruction struct{ Value string }
			if json.Unmarshal(body, &instruction) != nil || strings.Contains(instruction.Value, "descriptor") || strings.Contains(instruction.Value, "GODDARD_") {
				t.Fatal("private state exposed")
			}
			active[path] = true
		} else if method == http.MethodDelete {
			delete(active, path)
		} else {
			t.Fatal("unexpected method")
		}
		return []byte("null"), true
	}}
	attach := func() func() {
		c := streamSession{session: "ses_abc", oc: &openCodeSession{client: client}}
		if err := c.openCodeAgent(); err != nil {
			t.Fatal(err)
		}
		return c.oc.detach
	}
	first, second := attach(), attach()
	if len(active) != 2 {
		t.Fatal("attachment key reused")
	}
	first()
	launchers, _ := filepath.Glob(filepath.Join(dir, "goddard-opencode-agent-*", "goddard-agent"))
	if len(active) != 1 || len(launchers) != 1 {
		t.Fatal("retiring attachment revoked its replacement")
	}
	cmd := exec.Command(launchers[0], descriptor, "two words")
	cmd.Env = []string{"GODDARD_AGENT_TOKEN=fixture"}
	if err := cmd.Run(); err != nil {
		t.Fatal(err)
	}
	second()
	if _, err := os.Stat(launchers[0]); !os.IsNotExist(err) || len(active) > 0 {
		t.Fatal("launcher or instruction left behind")
	}
}

func TestOpenCodeFormValues(t *testing.T) {
	options := []any{object{"value": "actual", "label": "Choice"}}
	fields := []any{object{"type": "multiselect", "key": "a", "options": options}, object{"type": "boolean", "key": "b"}, object{"type": "integer", "key": "c"}, object{"type": "number", "key": "d"}}
	got := openCodeFormAnswer(fields, object{"a": []any{"Choice", "free"}, "b": "yes", "c": "12", "d": "NaN"})
	if !reflect.DeepEqual(got, object{"a": []string{"actual", "free"}, "b": true, "c": float64(12), "d": "NaN"}) {
		t.Fatalf("incorrect typed answer: %#v", got)
	}
}
