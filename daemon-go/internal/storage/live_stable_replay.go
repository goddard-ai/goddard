package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// ApplyStableLivePage reserves the tracked session against other live writes,
// projects a host page, and publishes its session and parser state only after
// the transcript and cursor commit together. The caller owns the runtime
// attachment and must stop it on an error or lost acknowledgement, reconciling
// before reusing authority. Runtime admission and event polling remain separate.
func (s *LiveSessions) ApplyStableLivePage(ctx context.Context, host StableAcknowledger, epoch uint64, expected StableLink, page runtimeipc.EventPage, nowSeconds, nowMillis uint64, newID func() (string, error), state StableProjectionState) (StablePageResult, StableProjectionState, error) {
	return s.applyStableLivePage(ctx, host, epoch, expected, page, nowSeconds, nowMillis, newID, state, nil, nil)
}

func (s *LiveSessions) applyStableLivePage(ctx context.Context, host StableAcknowledger, epoch uint64, expected StableLink, page runtimeipc.EventPage, nowSeconds, nowMillis uint64, newID func() (string, error), state StableProjectionState, notify func([]StableDriverEvent), wantsSnapshot func() bool) (StablePageResult, StableProjectionState, error) {
	var empty StablePageResult
	row, err := expected.normalized()
	if err != nil {
		return empty, state, err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	track := s.updates[row.SessionID]
	if track == nil || track.reserved || track.cold || track.missingDetail || track.ephemeral || track.baseline == nil || !sessionDetailLoaded(s.sessions[row.SessionID]) {
		s.mu.Unlock()
		return empty, state, ErrSessionWriteConflict
	}
	track.reserved = true
	snapshot, columns, baseline := cloneSession(s.sessions[row.SessionID]), cloneColumns(track.columns), *track.baseline
	s.mu.Unlock()
	defer func() { s.mu.Lock(); track.reserved = false; s.mu.Unlock() }()
	if s.db == nil {
		return empty, state, errors.New("session database is unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return empty, state, err
	}
	defer conn.Close()
	settled, err := loadStableSettledTurns(ctx, conn, row)
	if err != nil {
		return empty, state, err
	}
	state.SettledRuntimeTurns = settled
	products, err := loadStableRuntimeTurnProducts(ctx, conn, row)
	if err != nil {
		return empty, state, err
	}
	state.RuntimeTurnProducts = products
	pending, err := loadStableReasoningPending(ctx, conn, row, products)
	if err != nil {
		return empty, state, err
	}
	state.ReasoningPending = pending
	cursors, err := loadStableCodexReasoningCursors(ctx, conn, row, products)
	if err != nil {
		return empty, state, err
	}
	state.CodexReasoningCursors = cursors
	textCursors, err := loadStableCodexTextCursors(ctx, conn, row)
	if err != nil {
		return empty, state, err
	}
	state.CodexTextCursors = textCursors
	acpState, err := loadStableACPState(ctx, conn, row)
	if err != nil {
		return empty, state, err
	}
	state.ACPState = acpState
	var candidate *ExistingSessionWrite
	var nextColumns SessionColumns
	nextState := state
	var eventsOut []StableDriverEvent
	result, err := applyStablePage(ctx, conn, host, epoch, row, page, func(events []json.RawMessage) (*ExistingSessionWrite, error) {
		projectedState := state
		if columns.BossManaged {
			projectedState.employeeSteer = func(id, turn, message string) (employeeSteer, error) {
				return loadEmployeeSteer(ctx, conn, row.SessionID, id, turn, message)
			}
		}
		projectedColumns, projected, err := projectStablePage(columns, snapshot, events, nowSeconds, nowMillis, newID, &projectedState, &eventsOut, wantsSnapshot)
		if err != nil {
			return nil, err
		}
		candidate, err = PrepareExistingSessionWrite(projectedColumns, projected, &baseline)
		if err != nil {
			return nil, err
		}
		projectedState.employeeSteer = nil
		nextColumns, nextState = projectedColumns, projectedState
		return candidate, nil
	}, func(next *SessionWriteBaseline) {
		if next.hasTranscriptRevision {
			for i := range eventsOut {
				if eventsOut[i].Kind != "historicalTranscriptSnapshot" {
					continue
				}
				var payload map[string]json.RawMessage
				if json.Unmarshal(eventsOut[i].Payload, &payload) == nil && payload != nil {
					payload["transcriptRevision"], _ = json.Marshal(next.transcriptRevision)
					eventsOut[i].Payload, _ = json.Marshal(payload)
				}
			}
		}
		s.mu.Lock()
		s.sessions[row.SessionID] = candidate.Session()
		track.baseline = next
		track.columns = nextColumns
		track.version++
		track.dirty = false
		s.mu.Unlock()
		if notify != nil {
			notify(eventsOut)
		}
	}, &nextState)
	if err != nil || !result.Committed {
		return result, state, err
	}
	result.Events = eventsOut
	nextState.NewRuntimeTurnProducts = nil
	nextState.HistoricalChanged = false
	nextState.ReasoningPendingChanges = nil
	nextState.CodexReasoningCursorChanges = nil
	nextState.CodexTextCursorChanges = nil
	nextState.CodexTextCursorObserved = nil
	nextState.ACPStateChanged = false
	return result, nextState, nil
}
