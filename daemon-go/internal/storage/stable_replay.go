package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableAcknowledger is the runtime connection for the current control epoch.
type StableAcknowledger interface {
	Acknowledge(context.Context, uint64, runtimeipc.EventCursor) error
}

// StablePageResult distinguishes a durable commit from a lost acknowledgement.
// If Committed is true, the caller must publish the candidate even if AckErr is
// non-nil; a later attachment may acknowledge the stored cursor again.
type StableDriverEvent struct {
	httpMCP    *httpMCPObservation
	Kind       string
	Payload    json.RawMessage
	Replayable bool
}

type StablePageResult struct {
	Committed  bool
	Terminated bool
	Sequence   uint64
	AckErr     error
	Events     []StableDriverEvent
	caughtUp   bool
	endedTurns map[string]bool
}

// CaughtUp reports that the observed host high-water mark was fully applied.
func (r StablePageResult) CaughtUp() bool { return r.caughtUp }

// ApplyStablePage connects a validated replay page to the checkpoint and host
// acknowledgement. The caller must hold the task's lifecycle/write gate from
// before reading expected until this call returns, including publication. The
// projector must fully apply every event in order to a detached candidate and
// return its prepared write without publishing effects. Unsupported events must
// fail instead of being ignored. This does not implement provider projection.
func ApplyStablePage(ctx context.Context, conn *sql.Conn, host StableAcknowledger, epoch uint64, expected StableLink, page runtimeipc.EventPage, project func([]json.RawMessage) (*ExistingSessionWrite, error), publish func()) (StablePageResult, error) {
	if publish == nil {
		return StablePageResult{}, errors.New("stable runtime page handler is not initialized")
	}
	return applyStablePage(ctx, conn, host, epoch, expected, page, project, func(*SessionWriteBaseline) { publish() })
}

func applyStablePage(ctx context.Context, conn *sql.Conn, host StableAcknowledger, epoch uint64, expected StableLink, page runtimeipc.EventPage, project func([]json.RawMessage) (*ExistingSessionWrite, error), publish func(*SessionWriteBaseline), projected ...*StableProjectionState) (StablePageResult, error) {
	var result StablePageResult
	if host == nil || project == nil || publish == nil {
		return result, errors.New("stable runtime page handler is not initialized")
	}
	row, err := expected.normalized()
	if err != nil {
		return result, err
	}
	if row.Status != "live" {
		return result, errors.New("stable runtime link needs reconciliation")
	}
	last, err := validateStablePage(row, page)
	if err != nil {
		return result, err
	}
	if last == row.AppliedSeq {
		return result, nil
	}
	lifecycle, err := stableResourceLifecycle(page.Events)
	if err != nil {
		return result, err
	}
	applying, err := beginStableCheckpointForEpoch(ctx, conn, row, epoch)
	if err != nil {
		return result, err
	}
	write, err := project(page.Events)
	if err != nil {
		return result, err
	}
	var products map[string]string
	var pending map[string]uint8
	var cursors map[string]stableCodexReasoningCursor
	var textCursors map[string]*stableCodexTextCursor
	var textObserved map[string]bool
	var acpState *stableACPState
	needsRevision := false
	if len(projected) > 0 && projected[0] != nil {
		products = projected[0].NewRuntimeTurnProducts
		pending = projected[0].ReasoningPendingChanges
		cursors = projected[0].CodexReasoningCursorChanges
		textCursors = projected[0].CodexTextCursorChanges
		textObserved = projected[0].CodexTextCursorObserved
		if projected[0].ACPStateChanged {
			acpState = projected[0].ACPState
		}
		needsRevision = projected[0].HistoricalChanged
	}
	baseline, err := commitStableCheckpoint(ctx, conn, applying, last, write, epoch, products, pending, cursors, textCursors, textObserved, acpState, needsRevision, lifecycle)
	if err != nil {
		return result, err
	}
	result.Committed, result.Sequence = true, last
	publish(baseline)
	result.AckErr = host.Acknowledge(ctx, epoch, runtimeipc.EventCursor{SessionID: row.RuntimeSessionID, Generation: row.Generation, Applied: last})
	return result, nil
}

func validateStablePage(row StableLink, page runtimeipc.EventPage) (uint64, error) {
	last := row.AppliedSeq
	if page.HighWater < last || (last < math.MaxUint64 && page.RetainedFloor > last+1) {
		return last, errors.New("stable runtime event cursor cannot be replayed")
	}
	for _, raw := range page.Events {
		fields, fieldErr := strictFields(raw, "runtimeInstance", "sessionId", "generation", "sequence", "event")
		var event struct {
			RuntimeInstance string          `json:"runtimeInstance"`
			SessionID       string          `json:"sessionId"`
			Generation      *uint64         `json:"generation"`
			Sequence        *uint64         `json:"sequence"`
			Event           json.RawMessage `json:"event"`
		}
		var body struct {
			Kind string `json:"kind"`
		}
		if fieldErr != nil || json.Unmarshal(filteredJSON(fields), &event) != nil || event.Generation == nil || event.Sequence == nil {
			return last, errors.New("invalid stable runtime event")
		}
		bodyFields, bodyErr := strictFields(event.Event, "kind")
		if bodyErr != nil || json.Unmarshal(filteredJSON(bodyFields), &body) != nil || body.Kind == "" {
			return last, errors.New("invalid stable runtime event")
		}
		instance, e1 := wireuuid.Normalize(event.RuntimeInstance)
		session, e2 := wireuuid.Normalize(event.SessionID)
		if e1 != nil || e2 != nil || instance != row.RuntimeInstance || session != row.RuntimeSessionID || *event.Generation != row.Generation || last == math.MaxUint64 || *event.Sequence != last+1 || *event.Sequence > page.HighWater {
			return last, errors.New("stable runtime event owner or sequence mismatch")
		}
		last = *event.Sequence
	}
	if len(page.Events) == 0 && last < page.HighWater {
		return last, errors.New("stable runtime event page omitted available events")
	}
	return last, nil
}
