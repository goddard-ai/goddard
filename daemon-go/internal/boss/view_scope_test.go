package boss

import (
	"strings"
	"testing"
)

func TestScopedEmployeeViewFiltersBossRecords(t *testing.T) {
	const caller = "20000000-0000-4000-8000-000000000001"
	raw := []byte(`{
		"personas":[{"id":"20000000-0000-4000-8000-000000000005","name":"visible-persona"},{"id":"20000000-0000-4000-8000-000000000006","name":"hidden-persona"}],
		"personaDefaults":{"boss":{"proposal":"hidden-proposal"}},
		"employees":[
			{"sessionId":"20000000-0000-4000-8000-000000000001","supervisorId":"20000000-0000-4000-8000-000000000009","personaId":"20000000-0000-4000-8000-000000000005","bossAuthority":true,"expired":true},
			{"sessionId":"20000000-0000-4000-8000-000000000002","supervisorId":"20000000-0000-4000-8000-000000000001","name":"visible-report","assignment":{"outcomeId":"20000000-0000-4000-8000-000000000007"}},
			{"sessionId":"20000000-0000-4000-8000-000000000003","supervisorId":"20000000-0000-4000-8000-000000000009","name":"hidden-worker"}
		],
		"outcomes":[{"id":"20000000-0000-4000-8000-000000000007","name":"visible-outcome"},{"id":"20000000-0000-4000-8000-000000000008","name":"hidden-outcome"}],
		"completionReports":[{"employee":{"sessionId":"20000000-0000-4000-8000-000000000003"},"body":"hidden-report"}],
		"outbox":[{"sessionId":"20000000-0000-4000-8000-000000000002","body":"visible-notice"}],
		"employeePromptControls":{
 "20000000-0000-4000-8000-000000000001":{"successorId":"20000000-0000-4000-8000-000000000003","reason":"replaced"},
 "20000000-0000-4000-8000-000000000003":{"reason":"hidden-control"}
 },
 "chains":[{"name":"hidden-chain"}]
	}`)
	state, err := ProjectScopedView(raw, caller)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(state), "hidden-") || strings.Contains(string(state), "20000000-0000-4000-8000-000000000003") || !strings.Contains(string(state), "replaced") {
		t.Fatalf("employee received unrelated records: %s", state)
	}
	for _, name := range []string{"visible-report", "visible-persona", "visible-outcome", "visible-notice"} {
		if !strings.Contains(string(state), name) {
			t.Errorf("employee view omitted %s", name)
		}
	}
}
