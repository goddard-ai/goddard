//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func TestQueuedAdmissionMatchesRustAndBrokerRetry(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_queue_admission.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name, Identity, Reservation string
		Employee                    json.RawMessage               `json:"employee"`
		ModelLimits                 json.RawMessage               `json:"modelLimits"`
		Claim                       resourcebroker.AdmissionClaim `json:"claim"`
	}
	if err = json.Unmarshal(raw, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("invalid admission fixture: %v", err)
	}
	for _, tc := range cases {
		t.Run(tc.Name, func(t *testing.T) {
			state, err := json.Marshal(map[string]any{"identity": map[string]string{"id": tc.Identity}, "resourcePolicy": map[string]any{"modelLimits": tc.ModelLimits}})
			if err != nil {
				t.Fatal(err)
			}
			request, err := BuildQueuedAdmission(state, tc.Employee)
			if err != nil {
				t.Fatal(err)
			}
			if request.Reservation != tc.Reservation || !reflect.DeepEqual(request.Operation.Claim, tc.Claim) || request.Operation.ID != tc.Reservation || request.Operation.Purpose != "Fixture work" {
				t.Fatalf("unexpected request: %+v", request)
			}
			broker, err := resourcebroker.New(t.TempDir())
			if err != nil {
				t.Fatal(err)
			}
			for attempt := 0; attempt < 2; attempt++ {
				granted, status, err := TryQueuedAdmission(broker, request)
				if err != nil || !granted || len(status.Reservations) != 1 {
					t.Fatalf("attempt %d: granted=%v rows=%d err=%v", attempt, granted, len(status.Reservations), err)
				}
			}
		})
	}
}

func TestQueuedAdmissionHonorsModelCapsAndHumanInteraction(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_queue_admission.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Identity string                     `json:"identity"`
		Employee map[string]json.RawMessage `json:"employee"`
	}
	if err = json.Unmarshal(raw, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("invalid fixture: %v", err)
	}
	state, err := json.Marshal(map[string]any{"identity": map[string]string{"id": cases[0].Identity}, "resourcePolicy": map[string]any{"modelLimits": []any{map[string]any{"provider": "codex", "model": "fixture", "liveLimit": 1, "hardCap": 2}}}})
	if err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	prepare := func(session string, force, human bool) QueuedAdmission {
		t.Helper()
		employee := make(map[string]json.RawMessage)
		for k, v := range cases[0].Employee {
			employee[k] = v
		}
		employee["sessionId"], _ = json.Marshal(session)
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			t.Fatal(err)
		}
		ticket["forceStart"], _ = json.Marshal(force)
		ticket["humanInteraction"], _ = json.Marshal(human)
		employee["ticket"], _ = json.Marshal(ticket)
		raw, err := json.Marshal(employee)
		if err != nil {
			t.Fatal(err)
		}
		request, err := BuildQueuedAdmission(state, raw)
		if err != nil {
			t.Fatal(err)
		}
		return request
	}
	one := prepare("20000000-0000-4000-8000-000000000001", false, false)
	two := prepare("20000000-0000-4000-8000-000000000002", false, false)
	three := prepare("20000000-0000-4000-8000-000000000003", true, false)
	for _, tc := range []struct {
		name    string
		request QueuedAdmission
		want    bool
		rows    int
	}{
		{"ordinary", one, true, 1}, {"capacity blocks", two, false, 1},
		{"force reaches hard cap", three, true, 2},
		{"hard cap blocks", prepare("20000000-0000-4000-8000-000000000004", true, false), false, 2},
		{"human bypasses model cap", prepare("20000000-0000-4000-8000-000000000005", false, true), true, 3},
	} {
		t.Run(tc.name, func(t *testing.T) {
			granted, status, err := TryQueuedAdmission(broker, tc.request)
			if err != nil || granted != tc.want || len(status.Reservations) != tc.rows {
				t.Fatalf("granted=%v rows=%d: %v", granted, len(status.Reservations), err)
			}
			if !tc.want && (len(status.AdmissionBlockers) != 1 || status.AdmissionBlockers[0].Kind != "modelLimit") {
				t.Fatalf("wrong blockers: %+v", status.AdmissionBlockers)
			}
		})
	}
	// An idempotent broker retry cannot authorize a different ticket.
	changed := one
	changed.Operation.Claim.Model = "different-model"
	granted, _, err := TryQueuedAdmission(broker, changed)
	if err == nil || granted {
		t.Fatalf("mismatched existing claim was accepted: %v %v", granted, err)
	}

}
