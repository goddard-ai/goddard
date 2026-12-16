package storage

import (
	"encoding/json"
	"testing"
)

func TestStableReadonlyResolution(t *testing.T) {
	cases := []struct {
		name, provider, event, expected string
	}{
		{"codex read", "codex", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"method":"item/commandExecution/requestApproval","params":{"command":"goddard-agent read task"}}}`, `{"decision":"accept"}`},
		{"codex write", "codex", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"method":"item/commandExecution/requestApproval","params":{"command":"goddard-agent prompt task"}}}`, ""},
		{"codex wrong method", "codex", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"method":"other","params":{"command":"goddard-agent read task"}}}`, ""},
		{"devin read", "devin", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"toolCall":{"kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"kind":"reject_once","optionId":"no"},{"kind":"allow_once","optionId":"yes"}]}}`, `{"optionId":"yes"}`},
		{"devin without allow once", "devin", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"toolCall":{"kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"kind":"allow_always","optionId":"yes"}]}}`, ""},
		{"devin wrong tool", "devin", `{"kind":"requestOpened","class":"approval","requestId":"r","subject":{"toolCall":{"kind":"read","rawInput":{"command":"goddard-agent read task"}},"options":[{"kind":"allow_once","optionId":"yes"}]}}`, ""},
		{"input never approved", "codex", `{"kind":"requestOpened","class":"input","requestId":"r","subject":{"method":"item/commandExecution/requestApproval","params":{"command":"goddard-agent read task"}}}`, ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			id, resolution, ok := stableReadonlyResolution(tc.provider, json.RawMessage(`{"event":`+tc.event+`}`))
			if tc.expected == "" {
				if ok {
					t.Fatalf("unexpected automatic approval: %s %s", id, resolution)
				}
				return
			}
			if !ok || id != "r" || string(resolution) != tc.expected {
				t.Fatalf("resolution: %q %s %v", id, resolution, ok)
			}
		})
	}
}
