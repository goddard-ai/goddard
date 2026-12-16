package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableReceiptReader interface {
	Command(context.Context, string) (*runtimeipc.CommandReceipt, error)
}

// Refresh only the existing host command identity, before deciding whether a
// switch may retire the link. A missing receipt never authorizes a resend.
func refreshSwitchSubmissionReceipts(ctx context.Context, conn *sql.Conn, host stableReceiptReader, row StableLink) error {
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if intent.Phase != "attempting" || intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation {
			continue
		}
		if intent.Receipt != nil && !stableIntentAmbiguous(intent) {
			fields, err := strictFields(intent.Receipt.Disposition, "state")
			if err == nil && oneOf(jsonString(fields["state"]), "terminal", "rejected") {
				continue
			}
		}
		receipt, err := host.Command(ctx, intent.Submission.SubmitCommandID)
		if err != nil {
			return err
		}
		if receipt == nil {
			continue
		}
		id, err := wireuuid.Normalize(receipt.CommandID)
		if err != nil || id != intent.Submission.SubmitCommandID {
			return errors.New("runtime submission receipt identity changed")
		}
		if err = recordStableSubmissionReceipt(ctx, conn, row.SessionID, id, *receipt); err != nil {
			return err
		}
	}
	return nil
}
