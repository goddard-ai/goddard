package storage

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type pendingFixture map[string]*runtimeipc.PendingRequestSnapshot

func (f pendingFixture) PendingRequest(_ context.Context, _ uint64, _ runtimeipc.SessionRef, id string) (*runtimeipc.PendingRequestSnapshot, error) {
	return f[id], nil
}

func TestStablePendingRequestReconciliation(t *testing.T) {
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, AppliedSeq: 5}
	turn := "00000000-0000-4000-8000-000000000004"
	open := func(id string, seq int, turnID string) json.RawMessage {
		return json.RawMessage(fmt.Sprintf(`{"runtimeInstance":"%s","sessionId":"%s","generation":1,"sequence":%d,"turnId":"%s","event":{"kind":"requestOpened","requestId":"%s","class":"approval","subject":{"title":"Approve?"},"deadlineMs":null}}`, row.RuntimeInstance, row.RuntimeSessionID, seq, turnID, id))
	}
	pending := func(id string, seq int, turnID string) *runtimeipc.PendingRequestSnapshot {
		return &runtimeipc.PendingRequestSnapshot{RequestID: id, Answer: json.RawMessage(`{"state":"pending"}`), Opened: open(id, seq, turnID)}
	}
	fixture := pendingFixture{
		"late": pending("late", 4, turn), "early": pending("early", 2, turn), "replay": pending("replay", 6, turn),
		"finished":  pending("finished", 3, "00000000-0000-4000-8000-000000000005"),
		"uncertain": {RequestID: "uncertain", Answer: json.RawMessage(`{"state":"uncertain","detail":"ack lost"}`)},
	}
	result, err := ReconcileStablePendingRequests(context.Background(), fixture, 7, row, 6, []string{turn}, []string{"late", "early", "replay", "finished", "uncertain", "settled"})
	if err != nil {
		t.Fatal(err)
	}
	if result.Through != 6 || len(result.Restore) != 2 || !strings.Contains(string(result.Restore[0]), `"requestId":"early"`) || !strings.Contains(string(result.Restore[1]), `"requestId":"late"`) || !result.Unanswered["replay"] || result.Unanswered["finished"] || result.Unanswered["uncertain"] {
		t.Fatalf("wrong reconciliation: %+v", result)
	}
	fixture["late"].Opened = nil
	if _, err = ReconcileStablePendingRequests(context.Background(), fixture, 7, row, 6, []string{turn}, []string{"late"}); err == nil {
		t.Fatal("missing opening accepted")
	}
	fixture["late"] = pending("late", 4, turn)
	fixture["late"].Opened = json.RawMessage(strings.Replace(string(fixture["late"].Opened), row.RuntimeInstance, "00000000-0000-4000-8000-000000000099", 1))
	if _, err = ReconcileStablePendingRequests(context.Background(), fixture, 7, row, 6, []string{turn}, []string{"late"}); err == nil {
		t.Fatal("foreign opening accepted")
	}
	if _, err = ReconcileStablePendingRequests(context.Background(), fixture, 7, row, 6, []string{turn}, []string{"early", "early"}); err == nil {
		t.Fatal("duplicate request accepted")
	}
}
