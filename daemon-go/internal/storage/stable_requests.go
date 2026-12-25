package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StablePendingReader obtains the host's durable answer-delivery truth.
type StablePendingReader interface {
	PendingRequest(context.Context, uint64, runtimeipc.SessionRef, string) (*runtimeipc.PendingRequestSnapshot, error)
}

// StablePendingRequests separates openings to restore immediately from those
// expected in replay. Through and Unanswered suppress historical openings
// that were answered or belong to a finished turn.
type StablePendingRequests struct {
	Through    uint64
	Unanswered map[string]bool
	Restore    []json.RawMessage
	Openings   map[string]json.RawMessage
	// Unsettled answers or their consumption evidence have not been applied.
	// They are not safe to resend or clear from recovery state.
	Unsettled map[string]string
}

// The host attributes request openings in the envelope, not the event body.
// An absent attribution remains visible: the host deliberately does not guess
// when it cannot identify a single owning turn.
func ignoredStableRequest(opening json.RawMessage, ignored map[string]bool) (bool, error) {
	if len(ignored) == 0 {
		return false, nil
	}
	env, err := strictFields(opening, "turnId", "event")
	if err != nil {
		return false, err
	}
	event, err := strictFields(env["event"], "kind")
	if err != nil {
		return false, err
	}
	if jsonString(event["kind"]) != "requestOpened" {
		return false, nil
	}
	value := bytes.TrimSpace(env["turnId"])
	if len(value) == 0 || bytes.Equal(value, []byte("null")) {
		return false, nil
	}
	var turn string
	if json.Unmarshal(value, &turn) != nil {
		return false, errors.New("invalid runtime request turn")
	}
	turn, err = wireuuid.Normalize(turn)
	if err != nil {
		return false, errors.New("invalid runtime request turn")
	}
	return ignored[turn], nil
}

// The managed and attachment gates are held by the caller.
func (a *ManagedStableAttachment) ignoredManagedRequest(opening json.RawMessage) (bool, error) {
	ignored, err := ignoredStableRequest(opening, a.localHoldTurns)
	if err != nil || ignored {
		return ignored, err
	}
	return ignoredStableRequest(opening, a.attachment.state.SettledRuntimeTurns)
}

// ReconcileStablePendingRequests fetches original openings, never answers them.
// The caller must use a validated inventory from the same epoch and retain its
// attachment gate while consuming the result. This does not publish UI events.
func ReconcileStablePendingRequests(ctx context.Context, host StablePendingReader, epoch uint64, row StableLink, highWater uint64, openTurns []string, requestIDs []string) (StablePendingRequests, error) {
	var empty StablePendingRequests
	if host == nil {
		return empty, errors.New("pending request reader is unavailable")
	}
	row, err := row.normalized()
	if err != nil {
		return empty, err
	}
	if highWater < row.AppliedSeq {
		return empty, errors.New("pending request inventory is behind the applied cursor")
	}
	turns := make(map[string]bool, len(openTurns))
	for _, id := range openTurns {
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return empty, errors.New("invalid open runtime turn")
		}
		turns[id] = true
	}
	type opening struct {
		seq uint64
		raw json.RawMessage
	}
	var restore []opening
	result := StablePendingRequests{Through: highWater, Unanswered: make(map[string]bool), Openings: make(map[string]json.RawMessage), Unsettled: make(map[string]string)}
	seen := make(map[string]bool, len(requestIDs))
	for _, id := range requestIDs {
		if seen[id] {
			return empty, errors.New("duplicate pending runtime request")
		}
		seen[id] = true
		snapshot, err := host.PendingRequest(ctx, epoch, runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}, id)
		if err != nil {
			return empty, err
		}
		if snapshot == nil {
			// The inventory listed this request as unconsumed. The host can
			// ingest its answer between that inventory and this lookup, so the
			// corresponding event may still be beyond the committed cursor.
			result.Unsettled[id] = "consumedAfterInventory"
			continue
		}
		if snapshot.RequestID != id {
			return empty, errors.New("pending runtime request identity mismatch")
		}
		answer, err := strictFields(snapshot.Answer, "state", "detail")
		if err != nil {
			return empty, errors.New("invalid pending request answer")
		}
		state := jsonString(answer["state"])
		if !oneOf(state, "pending", "attempted", "accepted", "rejected", "uncertain") {
			return empty, errors.New("invalid pending request answer")
		}
		if state == "rejected" || state == "uncertain" {
			var detail string
			if len(answer["detail"]) == 0 || bytes.Equal(bytes.TrimSpace(answer["detail"]), []byte("null")) || json.Unmarshal(answer["detail"], &detail) != nil {
				return empty, errors.New("invalid pending request answer")
			}
		}
		if state != "pending" {
			result.Unsettled[id] = state
			continue
		}
		if len(snapshot.Opened) == 0 || bytes.Equal(bytes.TrimSpace(snapshot.Opened), []byte("null")) {
			return empty, errors.New("pending request opening is unavailable")
		}
		env, err := strictFields(snapshot.Opened, "runtimeInstance", "sessionId", "generation", "sequence", "turnId", "event")
		if err != nil {
			return empty, errors.New("invalid pending request opening")
		}
		instance, err1 := wireuuid.Normalize(jsonString(env["runtimeInstance"]))
		session, err2 := wireuuid.Normalize(jsonString(env["sessionId"]))
		var generation, seq *uint64
		if err1 != nil || err2 != nil || instance != row.RuntimeInstance || session != row.RuntimeSessionID || json.Unmarshal(env["generation"], &generation) != nil || generation == nil || *generation != row.Generation || json.Unmarshal(env["sequence"], &seq) != nil || seq == nil || *seq > highWater {
			return empty, errors.New("pending request belongs to another runtime")
		}
		event, err := strictFields(env["event"], "kind", "requestId", "class", "subject", "deadlineMs")
		var openingID *string
		if err != nil || jsonString(event["kind"]) != "requestOpened" || json.Unmarshal(event["requestId"], &openingID) != nil || openingID == nil || *openingID != id || !oneOf(jsonString(event["class"]), "tool", "approval", "input") || len(event["subject"]) == 0 {
			return empty, errors.New("pending runtime request opening mismatch")
		}
		if rawDeadline := bytes.TrimSpace(event["deadlineMs"]); len(rawDeadline) > 0 && !bytes.Equal(rawDeadline, []byte("null")) {
			var deadline uint64
			if json.Unmarshal(rawDeadline, &deadline) != nil {
				return empty, errors.New("invalid pending runtime request deadline")
			}
		}
		if rawTurn := bytes.TrimSpace(env["turnId"]); len(rawTurn) > 0 && !bytes.Equal(rawTurn, []byte("null")) {
			turn, err := wireuuid.Normalize(jsonString(rawTurn))
			if err != nil {
				return empty, errors.New("invalid pending request turn")
			}
			if !turns[turn] {
				continue
			}
		}
		result.Unanswered[id] = true
		result.Openings[id] = append(json.RawMessage(nil), snapshot.Opened...)
		if *seq <= row.AppliedSeq {
			restore = append(restore, opening{*seq, append(json.RawMessage(nil), snapshot.Opened...)})
		}
	}
	sort.SliceStable(restore, func(i, j int) bool { return restore[i].seq < restore[j].seq })
	for _, event := range restore {
		result.Restore = append(result.Restore, event.raw)
	}
	return result, nil
}
