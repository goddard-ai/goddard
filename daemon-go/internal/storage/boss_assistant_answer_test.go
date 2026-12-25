package storage

import (
	"encoding/json"
	"testing"
)

func TestProjectBossAssistantAnswerIsTranscriptOnlyAndReplaySafe(t *testing.T) {
	const report = "20000000-0000-4000-8000-000000000041"
	const prompt = "20000000-0000-4000-8000-000000000042"
	snapshot := sessionFields{
		"boss_managed": json.RawMessage("true"),
		"turns":        json.RawMessage(`[{"status":"running"}]`),
		"messages":     json.RawMessage(`[{"id":"` + prompt + `","content":"Provider text","display_content":"Human question\nsecond line"}]`),
	}
	candidate, payload, err := projectBossAssistantAnswer(snapshot, report, prompt, "An answer", 1)
	if err != nil {
		t.Fatal(err)
	}
	if string(candidate["turns"]) != string(snapshot["turns"]) {
		t.Fatal("Assistant answer modified Boss turns")
	}
	var message struct {
		TurnID        *string `json:"turn_id"`
		Role, Content string
		Notice        struct{ Type, Prompt, Excerpt string }
	}
	if err := json.Unmarshal(payload, &message); err != nil {
		t.Fatal(err)
	}
	if message.TurnID != nil || message.Role != "assistant" || message.Content != "An answer" ||
		message.Notice.Type != "bossAnswer" || message.Notice.Prompt != prompt || message.Notice.Excerpt != "Human question" {
		t.Fatalf("unexpected Assistant reply: %s", payload)
	}
	retry, _, err := projectBossAssistantAnswer(candidate, report, prompt, "An answer", 2)
	if retry != nil || err != nil {
		t.Fatalf("replay produced another change: %v", err)
	}
	if _, _, err := projectBossAssistantAnswer(candidate, report, prompt, "Different answer", 2); err == nil {
		t.Fatal("accepted a conflicting report ID")
	}
}
