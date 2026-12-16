package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type switchReceiptReader struct {
	receipt *runtimeipc.CommandReceipt
	err     error
	calls   []string
}

func (r *switchReceiptReader) Command(_ context.Context, id string) (*runtimeipc.CommandReceipt, error) {
	r.calls = append(r.calls, id)
	return r.receipt, r.err
}

func TestSwitchRefreshesOnlyOriginalSubmissionReceipt(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, AppliedSeq: 5, Status: "live"}
	submission := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000005", ProductTurnID: "00000000-0000-4000-8000-000000000006", DeliveryID: "00000000-0000-4000-8000-000000000007", RuntimeTurnID: "00000000-0000-4000-8000-000000000008", PermitCommandID: "00000000-0000-4000-8000-000000000009", SubmitCommandID: "00000000-0000-4000-8000-000000000010", Input: "private"}
	if err := insertStableSubmissionIntent(ctx, conn, row, submission); err != nil {
		t.Fatal(err)
	}
	if err := recordStableSubmissionReceipt(ctx, conn, row.SessionID, submission.SubmitCommandID, runtimeipc.CommandReceipt{CommandID: submission.SubmitCommandID, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}); err != nil {
		t.Fatal(err)
	}
	host := &switchReceiptReader{}
	if err := refreshSwitchSubmissionReceipts(ctx, conn, host, row); err != nil || len(host.calls) != 1 || host.calls[0] != submission.SubmitCommandID {
		t.Fatalf("missing receipt lookup: %v %v", host.calls, err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("missing host receipt released the switch")
	}
	host.err = errors.New("connection lost")
	if err := refreshSwitchSubmissionReceipts(ctx, conn, host, row); err == nil {
		t.Fatal("host failure accepted")
	}
	host.err = nil
	host.receipt = &runtimeipc.CommandReceipt{CommandID: submission.SubmitCommandID, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":5}`)}
	if err := refreshSwitchSubmissionReceipts(ctx, conn, host, row); err != nil {
		t.Fatal(err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err != nil {
		t.Fatalf("checkpointed terminal receipt rejected: %v", err)
	}
	count := len(host.calls)
	if err := refreshSwitchSubmissionReceipts(ctx, conn, host, row); err != nil || len(host.calls) != count {
		t.Fatalf("terminal receipt queried again: %v", err)
	}
}
