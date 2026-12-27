package backend

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestFriendSessionSource(t *testing.T) {
	live := storage.NewLiveSessions(nil)
	live.ReplaceProjects([]storage.Project{{ID: "shared", Path: "/shared"}, {ID: "other", Path: "/other"}})
	for i, project := range []string{"shared", "shared", "other", "shared"} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+1)
		entry := map[string]any{"project_id": project, "id": id, "status": "working", "title": "Task", "auto_title": "Summary", "created_at": 1, "last_reply_at": 2, "messages": []string{"private content"}, "provider_cursor": "private cursor"}
		if i == 1 {
			entry["archived_at"] = 3
		}
		if i == 3 {
			entry["side_chat_of"] = "00000000-0000-4000-8000-000000000001"
		}
		raw, err := json.Marshal(entry)
		if err != nil {
			t.Fatal(err)
		}
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		if err = live.Put(fields); err != nil {
			t.Fatal(err)
		}
	}
	source := FriendSessionSource(live)
	if len(source("/missing")) != 0 {
		t.Fatal("unknown project disclosed sessions")
	}
	list := source("/shared")
	if len(list) != 1 || list[0].ID != "00000000-0000-4000-8000-000000000001" || list[0].AutoTitle == nil || *list[0].AutoTitle != "Summary" || list[0].LastReplyAt == nil || *list[0].LastReplyAt != 2 {
		t.Fatal("wrong session summaries")
	}
	raw, err := json.Marshal(list)
	if err != nil || strings.Contains(string(raw), "private") {
		t.Fatal("private content escaped")
	}
}
