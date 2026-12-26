package boss

import (
	"encoding/json"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestWorkOverviewCountsCurrentWork(t *testing.T) {
	raw := json.RawMessage(`{"sessionId":"boss","identity":{"id":"internal"},
		"employees":[{"sessionId":"employee","state":"working","blocker":{}},{"sessionId":"queued","state":"queued"}],
		"outcomes":[{"state":"open","handoffs":[{},{"resolution":{}}]},{"state":"completed"}]}`)
	projects := []storage.Project{{ID: "project", Name: "Product"}, {ID: "internal", Name: "Boss workspace"}}
	var sessions []storage.SessionListEntry
	for _, entry := range []string{
		`{"id":"task","project_id":"project","status":"working","title":"Private detail"}`,
		`{"id":"employee","project_id":"project","status":"idle","archived_at":123}`,
		`{"id":"side","project_id":"project","status":"waiting","side_chat_of":"task"}`,
		`{"id":"boss","project_id":"internal","status":"working"}`,
	} {
		var projection map[string]json.RawMessage
		if err := json.Unmarshal([]byte(entry), &projection); err != nil {
			t.Fatal(err)
		}
		sessions = append(sessions, storage.SessionListEntry{Started: true, Projection: projection})
	}
	text, err := WorkOverview(raw, projects, sessions, 0)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"Product: 1 task (1 active), 1 employee (1 blocked)", "employees: 1 live", "tasks: 1 open (1 handoff awaiting a decision)"} {
		if !strings.Contains(text, want) {
			t.Errorf("missing %q from %q", want, text)
		}
	}
	for _, absent := range []string{"Private detail", "Boss workspace", "waiting)"} {
		if strings.Contains(text, absent) {
			t.Errorf("unexpected %q in %q", absent, text)
		}
	}
}
