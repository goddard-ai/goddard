package backend

import "testing"

func TestBossSummonFingerprintMatchesRustRequestShape(t *testing.T) {
	model, provider, kind, tier := "fixture", "codex", "research", "default"
	input := BossSummonRequest{JobTitle: "Review", Prompt: "a < b", Project: "/project", WorkGoal: "actor", Model: &model, Provider: &provider, AssignmentKind: &kind, ServiceTier: &tier}
	current, legacy, err := BossSummonFingerprints(input)
	if err != nil {
		t.Fatal(err)
	}
	const rust = `{"adoptWorktree":null,"afterSuccess":null,"allowBurst":false,"assignmentKind":"research","baseBranch":null,"bossAuthority":false,"finishesOutcome":false,"groupId":null,"icon":null,"item":null,"jobTitle":"Review","model":"fixture","needsAttention":false,"newOutcome":null,"outcomeId":null,"permissions":null,"personaId":null,"plan":null,"prerequisites":[],"priority":null,"project":"/project","prompt":"a < b","provider":"codex","purpose":"helping","reasoningEffort":null,"resources":null,"serviceTier":"default","workGoal":"actor","workspace":null}`
	if current != rust || legacy == "" || current == legacy || !MatchBossSummonFingerprint(rust, current, legacy) {
		t.Fatalf("current=%s legacy=%s", current, legacy)
	}
	explicit := "building"
	input.Purpose = &explicit
	changed, legacy, err := BossSummonFingerprints(input)
	if err != nil || legacy != "" || MatchBossSummonFingerprint(rust, changed, legacy) {
		t.Fatalf("explicit change matched Rust intent: current=%s legacy=%s err=%v", changed, legacy, err)
	}
	if !MatchBossSummonFingerprint(`{"prompt":"a \u003c b","priority":9007199254740993}`, `{"priority":9007199254740993,"prompt":"a < b"}`) ||
		MatchBossSummonFingerprint(`{"priority":9007199254740993}`, `{"priority":9007199254740992}`) {
		t.Fatal("fingerprint comparison mishandled encoding or priority")
	}
}
