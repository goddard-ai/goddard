package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestValidateAssistantLaunch(t *testing.T) {
	const valid = `{"workGoal":"assistant","ticket":{"provider":"codex","workspace":"local","assistantPrompt":"20000000-0000-4000-8000-000000000042"}}`
	for _, tc := range []struct {
		name, record, mode, workspace string
		allowed                       bool
	}{
		{"read-only", valid, "ask", "local", true},
		{"write-enabled", valid, "autoAcceptEdits", "local", false},
		{"saved worktree", valid, "ask", "worktree", false},
		{"ticket adoption", strings.Replace(valid, `"local"`, `"adopt"`, 1), "ask", "local", false},
		{"other provider", strings.Replace(valid, "codex", "devin", 1), "ask", "local", false},
		{"missing origin", strings.Replace(valid, "20000000-0000-4000-8000-000000000042", "", 1), "ask", "local", false},
		{"boss authority", strings.Replace(valid, `"ticket":`, `"bossAuthority":true,"ticket":`, 1), "ask", "local", false},
		{"actor", `{"workGoal":"actor"}`, "autoAcceptEdits", "worktree", true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			err := ValidateAssistantLaunch(json.RawMessage(tc.record), tc.mode, tc.workspace)
			if (err == nil) != tc.allowed {
				t.Fatalf("allowed = %v, got %v", tc.allowed, err)
			}
		})
	}
}
