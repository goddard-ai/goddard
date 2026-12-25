//go:build darwin || linux

package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestAgentTranscriptMatchesRust(t *testing.T) {
	oracle := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if oracle == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to Rust session oracle")
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	session, err := live.Hydrate(context.Background(), fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	var messages []map[string]any
	if err = json.Unmarshal(session["messages"], &messages); err != nil {
		t.Fatal(err)
	}
	messages[0]["hidden"] = false
	messages[0]["display_content"] = "before \ufff9\\*chip\\*\ufffa after"
	messages[1]["content"] = strings.Repeat("界a", 10000)
	session["messages"], _ = json.Marshal(messages)
	var blocks []map[string]any
	if err = json.Unmarshal(session["transcript_blocks"], &blocks); err != nil {
		t.Fatal(err)
	}
	content := blocks[0]["content"].(map[string]any)
	activities := content["data"].([]any)
	activity := activities[0].(map[string]any)
	activity["detail"] = "detail"
	activity["arguments"] = "arguments"
	activity["output"] = strings.Repeat("界", 9000)
	session["transcript_blocks"], _ = json.Marshal(blocks)
	compare := func(turn *uint64) {
		t.Helper()
		input, _ := json.Marshal(map[string]any{"session": session, "turn": turn})
		cmd := exec.CommandContext(t.Context(), oracle, "agent-transcript")
		cmd.Stdin = bytes.NewReader(input)
		output, err := cmd.Output()
		if err != nil {
			t.Fatalf("Rust oracle: %v", err)
		}
		var expected any
		if err = json.Unmarshal(output, &expected); err != nil {
			t.Fatal(err)
		}
		actual, err := buildAgentTranscript(session, turn)
		if err != nil {
			t.Fatal(err)
		}
		encoded, _ := json.Marshal(actual)
		var got any
		_ = json.Unmarshal(encoded, &got)
		if !reflect.DeepEqual(got, expected) {
			t.Fatalf("Go and Rust transcripts differ for turn %v", turn)
		}
	}
	turn := uint64(1)
	compare(nil)
	compare(&turn)
	var longMessages []map[string]any
	for i := 0; i < 24; i++ {
		message := map[string]any{}
		for k, v := range messages[1] {
			message[k] = v
		}
		message["content"] = strings.Repeat("long text ", 2000)
		longMessages = append(longMessages, message)
	}
	session["messages"], _ = json.Marshal(longMessages)
	compare(nil)
	compare(&turn)
}
