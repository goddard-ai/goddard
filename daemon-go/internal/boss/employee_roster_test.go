package boss

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestEmployeeRoster(t *testing.T) {
	const raw = `{"employees":[
 {"identity":{"name":"Zed"},"sessionId":"missing","jobTitle":"Engineer","state":"expired","expiredAt":1,"expiry":{"cause":"exitedMidTurn"}},
 {"identity":{"name":"Chris"},"sessionId":"c","jobTitle":"Writer"},
 {"identity":{"name":"Ada"},"sessionId":"a","jobTitle":"Engineer"},
 {"identity":{"name":"Ben"},"sessionId":"b","jobTitle":"Designer","blocker":"waiting"}],
 "waves":[{"id":"one","members":[{"outcome":"finished"},{}]},{"id":"two","members":[{"outcome":"failed"}],"resolvedAt":5}]}`
	var sessions []storage.SessionListEntry
	for _, record := range []string{
		`{"id":"a","project_id":"p","provider":"claude","model":null,"updated_at":86400,"status":"connecting","workspace":{"kind":"worktree","branch":"topic","baseBranch":"main"}}`,
		`{"id":"b","project_id":"p","provider":"codex","model":"test","updated_at":86341,"status":"working","queued_messages":[{"text":"private"}],"workspace":{"kind":"newWorktree","baseBranch":"main"}}`,
		`{"id":"c","project_id":"p","provider":"pi","updated_at":82801,"status":"background","queued_messages":[ ]}`,
	} {
		var row map[string]json.RawMessage
		if err := json.Unmarshal([]byte(record), &row); err != nil {
			t.Fatal(err)
		}
		sessions = append(sessions, storage.ProjectLiveSession(row))
	}
	got, err := EmployeeRoster(json.RawMessage(raw), []storage.Project{{ID: "p", Name: "workspace"}}, sessions, 86401)
	const want = `3 live: 1 working, 0 idle, 1 finishing, 1 blocked, 1 queued
Ada (Engineer) — claude/auto, working 1s, workspace/topic
Ben (Designer) — codex/test, blocked 1m, workspace/main [blocker, queued]
Chris (Writer) — pi/auto, finishing 1h, workspace
Zed (Engineer) — unknown/auto, expired (exited-mid-turn) 1d, unknown project
wave "one" in flight — 1/2 members done
wave "two" resolved — 1/1 members done`
	if err != nil || got != want {
		t.Fatalf("roster: %v\n%s", err, got)
	}
}
