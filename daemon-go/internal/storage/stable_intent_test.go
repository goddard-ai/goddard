package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStableIntentsFenceUnknownAndAllowKnownDelivery(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	const task = "00000000-0000-4000-8000-000000000001"
	const command = "00000000-0000-4000-8000-000000000002"
	row := StableLink{SessionID: task, RuntimeInstance: "00000000-0000-4000-8000-000000000003", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", Generation: 1}
	input := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000005", ProductTurnID: "00000000-0000-4000-8000-000000000006", DeliveryID: "00000000-0000-4000-8000-000000000007", RuntimeTurnID: "00000000-0000-4000-8000-000000000008", PermitCommandID: "00000000-0000-4000-8000-000000000009", SubmitCommandID: command, Input: "saved"}
	list, err := ListStableSubmissionIntents(ctx, conn, task)
	if err != nil || len(list) != 0 {
		t.Fatalf("empty discovery: %d %v", len(list), err)
	}
	if err = insertStableSubmissionIntent(ctx, conn, row, input); err != nil {
		t.Fatal(err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, task, &row); err == nil {
		t.Fatal("missing receipt did not fence")
	}
	for _, tc := range []struct {
		state     string
		ambiguous bool
	}{{"recorded", true}, {"dispatchAttempted", true}, {"uncertain", true}, {"dispatchPending", false}, {"providerAccepted", false}, {"rejected", false}, {"terminal", false}} {
		payload := `{"state":"` + tc.state + `"}`
		if tc.state == "terminal" {
			payload = `{"state":"terminal","outcome":{"kind":"completed"}}`
		}
		if tc.state == "rejected" {
			payload = `{"state":"rejected","code":"invalidAction","detail":"refused"}`
		}
		receipt := runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(payload)}
		if err = recordStableSubmissionReceipt(ctx, conn, task, command, receipt); err != nil {
			t.Fatal(err)
		}
		err = ensureNoAmbiguousStableIntents(ctx, conn, task, &row)
		if (err != nil) != tc.ambiguous {
			t.Fatalf("state %s: %v", tc.state, err)
		}
	}
	for _, malformed := range []string{`{"state":"terminal"}`, `{"state":"rejected"}`, `{"state":"providerAccepted","state":"terminal"}`} {
		if !stableIntentAmbiguous(StableSubmissionIntent{Receipt: &runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(malformed)}}) {
			t.Fatalf("malformed receipt authorized another submission: %s", malformed)
		}
	}
	accepted := runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}
	if err = recordStableSubmissionReceipt(ctx, conn, task, command, accepted); err != nil {
		t.Fatal(err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, task, nil); err == nil {
		t.Fatal("new owner accepted a prior live delivery")
	}
	list, err = ListStableSubmissionIntents(ctx, conn, task)
	if err != nil || len(list) != 1 || list[0].Submission != input || list[0].Receipt == nil {
		t.Fatalf("discovery mismatch: %d %v", len(list), err)
	}
	different := input
	different.MessageID = "00000000-0000-4000-8000-000000000010"
	different.SubmitCommandID = input.PermitCommandID
	different.PermitCommandID = "00000000-0000-4000-8000-000000000011"
	if err = insertStableSubmissionIntent(ctx, conn, row, different); err == nil {
		t.Fatal("cross-command identity reuse accepted")
	}
}
