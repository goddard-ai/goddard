package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ExperimentalBossPromptReceiptForReport validates an already-committed Boss
// ticket receipt even though the Boss write invalidated the source route. The
// caller must hold the host controller gate, freshly inspect that host, select
// a live source under its lifecycle gate, and own an immediate SQLite write
// transaction through any subsequent report. validateOwner must only read
// transaction-local state and check the selected in-memory owner. This does not reactivate a route,
// schedule a ticket, report to the host, or support a successor controller.
func ExperimentalBossPromptReceiptForReport(ctx context.Context, conn *sql.Conn, link StableLink, runtime string, epoch uint64, expected runtimeipc.ForwardedRequest, observed *runtimeipc.InspectedIngress, validateOwner func(context.Context, *sql.Conn) error) (json.RawMessage, error) {
	invalid := errAgentPromptIngressUncertain
	if ctx == nil || conn == nil || observed == nil || validateOwner == nil || epoch == 0 || link.Generation > math.MaxInt64 || link.Status != "live" || expected.Session.SessionID != link.RuntimeSessionID || expected.Session.Generation != link.Generation {
		return nil, invalid
	}
	if normalized, err := wireuuid.Normalize(runtime); err != nil || normalized != runtime || runtime == "00000000-0000-0000-0000-000000000000" {
		return nil, invalid
	}
	if observed.Request.RequestID != expected.RequestID || observed.Request.Session != expected.Session || observed.Request.GrantID != expected.GrantID || observed.Request.Class != expected.Class || observed.Request.DeadlineMS != expected.DeadlineMS || !bytes.Equal(observed.Request.Subject, expected.Subject) || !observed.Forwarded {
		return nil, invalid
	}
	disposition, err := strictFields(observed.Disposition, "state", "result")
	state := jsonString(disposition["state"])
	if err != nil || (state != "forwarded" && (state != "completed" || validateAgentSteerHostResult(disposition["result"]) != nil)) {
		return nil, invalid
	}
	if err := conn.Raw(func(driverConn any) error {
		sqlite, ok := driverConn.(interface{ AutoCommit() bool })
		if !ok || sqlite.AutoCommit() {
			return errors.New("Boss prompt reporting requires a SQLite transaction")
		}
		return nil
	}); err != nil {
		return nil, err
	}
	var before, after int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return nil, err
	}
	if err := validateOwner(ctx, conn); err != nil {
		return nil, err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after != before {
		return nil, invalid
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return nil, invalid
	}
	stored, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != link {
		return nil, invalid
	}
	var route bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_daemon_routes WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND daemon_runtime_id=? AND controller_epoch=? AND state='invalid' AND write_fence_version=5 AND checkpoint_pending=0)`, link.SessionID, link.Namespace, link.RuntimeInstance, link.RuntimeSessionID, int64(link.Generation), runtime, strconv.FormatUint(epoch, 10)).Scan(&route); err != nil || !route {
		return nil, invalid
	}
	var kind, admissionEpoch string
	if err := conn.QueryRowContext(ctx, `SELECT admission_kind,epoch FROM go_stable_agent_prompt_admissions WHERE request_id=?`, expected.RequestID).Scan(&kind, &admissionEpoch); err != nil || kind != "boss-ticket-v1" || admissionEpoch != strconv.FormatUint(epoch, 10) {
		return nil, invalid
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, link.SessionID, expected.Session, expected, link.Namespace, link.RuntimeInstance)
	if err != nil || !found || !bytes.Equal(outcome, []byte(`{"outcome":"completed","result":{"type":"ack"}}`)) {
		return nil, invalid
	}
	return outcome, nil
}
