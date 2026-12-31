package boss

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestCounselContext(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	var records []any
	for i := range 12 {
		status := "completed"
		if i == 0 || i == 10 {
			status = "later"
		}
		records = append(records, map[string]any{"id": fmt.Sprintf("20000000-0000-4000-8000-%012d", i), "title": fmt.Sprintf("record-%02d", i), "instruction": strings.Repeat("猫", 800) + "sensitive tail", "status": status, "reason": "unneeded"})
	}
	raw, _ := json.Marshal(map[string]any{"counsel": map[string]any{"sessionId": task, "recommendations": records}})
	friends := "friends"
	projects := []storage.Project{{ID: "a", Name: "Project"}, {ID: "b", Kind: &friends}}
	var sessions []storage.SessionListEntry
	for i := range 25 {
		row := map[string]json.RawMessage{"project_id": json.RawMessage(`"a"`), "status": json.RawMessage(`"idle"`), "messages": json.RawMessage(`[{"content":"private transcript"}]`)}
		row["id"], _ = json.Marshal(fmt.Sprint(i))
		row["title"], _ = json.Marshal(fmt.Sprintf("task-%02d", i))
		row["updated_at"], _ = json.Marshal(i)
		switch i {
		case 24:
			row["id"], _ = json.Marshal(task)
		case 23:
			row["project_id"] = json.RawMessage(`"b"`)
		case 22:
			row["side_chat_of"] = json.RawMessage(`"parent"`)
		case 21:
			row["archived_at"] = json.RawMessage("100")
		}
		sessions = append(sessions, storage.ProjectLiveSession(row))
	}
	got, err := CounselContext(raw, task, projects, sessions)
	if err != nil {
		t.Fatal(err)
	}
	for _, secret := range []string{"task-24", "task-23", "task-22", "task-01", "sensitive tail", "private transcript", "unneeded", "record-01", "record-02", "{records}"} {
		if strings.Contains(got, secret) {
			t.Errorf("unexpected %s", secret)
		}
	}
	for _, want := range []string{"task-21", "task-02", `"archived":true`, "record-00", "record-10", "record-11", "record-03"} {
		if strings.Count(got, want) != 1 {
			t.Errorf("expected exactly one %s", want)
		}
	}
	if _, err := CounselContext(raw, "other", projects, sessions); err == nil {
		t.Fatal("unrelated caller obtained Counsel context")
	}
}
