//go:build darwin || linux

package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestWorkspaceLaunchContextPreservesParkedMessages(t *testing.T) {
	const id = "30000000-0000-4000-8000-000000000009"
	raw := json.RawMessage(`{"employees":[{"sessionId":"` + id + `","ticket":{"workspaceMovedFrom":"/old"}}]}`)
	for _, parked := range []string{"", "review my changes", workspaceContinuation} {
		launch := EmployeeLaunch{Brief: workspaceContinuation, Workspace: "/new"}
		if parked != "" {
			launch.Brief += "\n\n" + parked
		}
		prefix, err := WorkspaceLaunchContext(raw, id, &launch)
		if err != nil || !strings.Contains(prefix, "now /new") || !strings.Contains(prefix, "before, /old") || launch.Hidden != (parked == "") || launch.VisibleBrief != parked {
			t.Fatal("workspace instructions changed a parked prompt", launch, err)
		}
	}
	launch := EmployeeLaunch{Workspace: "/old", Brief: workspaceContinuation}
	if _, err := WorkspaceLaunchContext(raw, id, &launch); err == nil {
		t.Fatal("launched in old checkout")
	}
}
