package subagents

import "testing"

func TestCodexDefaultHintMatchesRust(t *testing.T) {
	if (Choices{}).CodexHint() != roster.Codex || len(roster.Agents) != 4 {
		t.Fatal("Codex role list changed")
	}
}
