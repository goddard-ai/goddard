package backend

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestClaudeNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	dir := filepath.Join(root, "projects", "fixture")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	a := "11111111-1111-4111-8111-111111111111"
	progress := "22222222-2222-4222-8222-222222222222"
	reply := "33333333-3333-4333-8333-333333333333"
	source := fmt.Sprintf(`{"type":"user","uuid":%q,"message":{"content":"first"},"teamName":"remove"}
{"type":"progress","uuid":%q,"parentUuid":%q}
{"type":"assistant","uuid":%q,"parentUuid":%q,"logicalParentUuid":%q,"message":{"content":"reply"}}
{"type":"user","uuid":"after","parentUuid":%q,"message":{"content":"later"}}
{"type":"content-replacement","sessionId":%q,"replacements":[{"text":"replacement"}]}
`, a, progress, a, reply, progress, a, reply, fixtureID)
	path := filepath.Join(dir, fixtureID+".jsonl")
	if err := os.WriteFile(path, []byte(source), 0600); err != nil {
		t.Fatal(err)
	}
	payload := map[string]any{"provider": "claude", "session_id": fixtureID, "turn_count": 1, "title": " Branch "}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	raw, _ := json.Marshal(cmd)
	if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, fixtureID); err == nil {
		t.Fatal("agent could fork a session")
	}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	run := func(client *websocket.Conn) []map[string]any {
		result := request(client, 3991, cmd)["result"].(map[string]any)
		cursor := result["cursor"].(map[string]any)
		ids := result["messageIds"].(map[string]any)
		id := cursor["sessionId"].(string)
		if result["sourceResumeAt"] != reply || cursor["resumeAt"] != ids[reply] || id == fixtureID || len(ids) != 3 {
			t.Fatalf("fork result mismatch: %v", result)
		}
		fork := filepath.Join(dir, id+".jsonl")
		info, err := os.Stat(fork)
		if err != nil || info.Mode().Perm() != 0600 {
			t.Fatal("fork must be owner-only")
		}
		data, err := os.ReadFile(fork)
		if err != nil {
			t.Fatal(err)
		}
		var rows []map[string]any
		for _, line := range strings.Split(strings.TrimSpace(string(data)), "\n") {
			var row map[string]any
			if json.Unmarshal([]byte(line), &row) != nil || row["sessionId"] != id {
				t.Fatal("invalid fork record")
			}
			for _, key := range []string{"uuid", "parentUuid", "logicalParentUuid"} {
				for old, newID := range ids {
					if row[key] == newID {
						row[key] = old
					}
				}
			}
			if len(rows) >= 2 {
				delete(row, "uuid")
			}
			delete(row, "timestamp")
			delete(row, "sessionId")
			rows = append(rows, row)
		}
		if len(rows) != 4 || rows[1]["parentUuid"] != a || rows[1]["logicalParentUuid"] != a || rows[3]["customTitle"] != "Branch" {
			t.Fatalf("wrong fork rows: %v", rows)
		}
		return rows
	}
	if !reflect.DeepEqual(run(goClient), run(rustClient)) {
		t.Fatal("Claude fork files differ")
	}
	data, err := os.ReadFile(path)
	if err != nil || string(data) != source {
		t.Fatal("fork modified source")
	}
}

func TestMuseNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "muse", "binary": filepath.Join(root, "muse"), "turn_count": 2, "session_id": "fork"}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	got, want := request(goClient, 3992, cmd), request(rustClient, 3992, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Muse fork Go=%v Rust=%v", got, want)
	}
	for _, count := range []int{0, 3} {
		payload["turn_count"] = count
		raw, _ := json.Marshal(cmd)
		if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, ""); err == nil {
			t.Fatal("invalid Muse fork allowed")
		}
	}
}

func TestOpenCodeNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	setupOpenCodeSessions(t, root)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "openCode", "binary": filepath.Join(root, "opencode"), "turn_count": 1, "session_id": "ses_native"}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	got, want := request(goClient, 3993, cmd), request(rustClient, 3993, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("OpenCode fork Go=%v Rust=%v", got, want)
	}
}
