package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"reflect"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type pendingIngressIdentity struct {
	session runtimeipc.SessionRef
	id      string
}

// pendingIngressInventory extracts only host-owned identities. Individual
// records must still be inspected and matched to durable local evidence.
func pendingIngressInventory(raw json.RawMessage, epoch uint64, instance string) ([]pendingIngressIdentity, error) {
	fields, err := strictFields(raw, "runtimeInstance", "epoch", "sessions")
	if err != nil {
		return nil, errors.New("invalid runtime ingress inventory")
	}
	var gotEpoch *uint64
	var sessions []json.RawMessage
	if jsonString(fields["runtimeInstance"]) != instance || json.Unmarshal(fields["epoch"], &gotEpoch) != nil || gotEpoch == nil || *gotEpoch != epoch || json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return nil, errors.New("invalid runtime ingress inventory")
	}
	seen := make(map[string]int)
	var result []pendingIngressIdentity
	for _, rawSession := range sessions {
		entry, err := strictFields(rawSession, "session", "pendingIngress")
		if err != nil {
			return nil, errors.New("invalid runtime ingress inventory")
		}
		var ref struct {
			SessionID  *string `json:"sessionId"`
			Generation *uint64 `json:"generation"`
		}
		var ids []string
		if json.Unmarshal(entry["session"], &ref) != nil || ref.SessionID == nil || ref.Generation == nil || json.Unmarshal(entry["pendingIngress"], &ids) != nil || ids == nil {
			return nil, errors.New("invalid runtime ingress inventory")
		}
		sid, err := wireuuid.Normalize(*ref.SessionID)
		if err != nil || sid != *ref.SessionID {
			return nil, errors.New("invalid runtime ingress inventory")
		}
		for _, id := range ids {
			normal, err := wireuuid.Normalize(id)
			if err != nil || normal != id {
				return nil, errors.New("invalid runtime ingress inventory")
			}
			seen[id]++
			result = append(result, pendingIngressIdentity{runtimeipc.SessionRef{SessionID: sid, Generation: *ref.Generation}, id})
		}
	}
	unique := result[:0]
	for _, item := range result {
		if seen[item.id] == 1 {
			unique = append(unique, item)
		}
	}
	return unique, nil
}

// reportCompletedAgentAsk verifies every persisted binding and holds SQLite's
// write reservation until reporting finishes, so task deletion cannot redact
// the answer between the check and delivery. It never promotes an intent.
func reportCompletedAgentAsk(ctx context.Context, db *sql.DB, task, namespace, instance string, observed *runtimeipc.InspectedIngress, report func(json.RawMessage) (bool, error)) (bool, error) {
	if observed == nil || !observed.Forwarded || report == nil || observed.Request.Session.Generation > math.MaxInt64 || !isDeferredAgentAsk(observed.Request) {
		return false, nil
	}
	var state struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &state) != nil || (state.State != "forwarded" && state.State != "uncertain") {
		return false, nil
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return false, err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	r := observed.Request
	var outcome string
	err = conn.QueryRowContext(ctx, `SELECT r.outcome FROM stable_runtime_receipts r
JOIN go_stable_ask_admissions a ON a.request_id=r.request_id AND a.task_id=r.session_id AND a.generation=r.generation AND a.class=r.class
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_cards c ON c.request_id=a.request_id AND c.task_id=a.task_id AND c.runtime_session_id=a.runtime_session_id AND c.generation=a.generation AND c.runtime_instance=h.runtime_instance
JOIN go_stable_ask_answers z ON z.request_id=a.request_id AND z.task_id=a.task_id AND z.outcome_json=r.outcome
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND c.questions_json!='null'`, r.RequestID, task, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), namespace, instance).Scan(&outcome)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	var value struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if json.Unmarshal([]byte(outcome), &value) != nil || value.Outcome != "completed" || value.Result.Type != "agentAskResult" {
		return false, nil
	}
	return report(json.RawMessage(outcome))
}

// recoverCompletedAgentAsks examines a bounded rotating slice of the host's
// outstanding requests. It reports only fully committed answers and never
// calls the executor or recreates a card.
func recoverCompletedAgentAsks(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, cursor *int) error {
	if !service.SupportsCapability("service-ingress-inspect-v1") {
		return nil
	}
	var tables int
	if err := db.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_ask_admissions','go_stable_ask_hosts','go_stable_ask_cards','go_stable_ask_answers')`).Scan(&tables); err != nil {
		return err
	}
	if tables != 4 {
		return nil
	}
	epoch := controller.Grant().Epoch
	namespace, instance := controller.Identity()
	return controller.WithIngressInventory(ctx, func(raw json.RawMessage) error {
		pending, err := pendingIngressInventory(raw, epoch, instance)
		if err != nil {
			return err
		}
		if len(pending) == 0 {
			*cursor = 0
			return nil
		}
		start := *cursor % len(pending)
		count := len(pending)
		if count > 16 {
			count = 16
		}
		*cursor = (start + count) % len(pending)
		for i := 0; i < count; i++ {
			item := pending[(start+i)%len(pending)]
			if item.session.Generation > math.MaxInt64 {
				continue
			}
			if controller.DeferredIngressActive(item.id) {
				continue
			}
			var task string
			err := db.QueryRowContext(ctx, `SELECT a.task_id FROM go_stable_ask_admissions a JOIN go_stable_ask_hosts h ON h.request_id=a.request_id JOIN stable_runtime_receipts r ON r.request_id=a.request_id JOIN go_stable_ask_answers z ON z.request_id=a.request_id AND z.task_id=a.task_id AND z.outcome_json=r.outcome WHERE a.request_id=? AND a.runtime_session_id=? AND a.generation=? AND h.namespace=? AND h.runtime_instance=? AND r.outcome!=?`, item.id, item.session.SessionID, item.session.Generation, namespace, instance, string(stableIngressPending)).Scan(&task)
			if errors.Is(err, sql.ErrNoRows) {
				continue
			}
			if err != nil {
				return err
			}
			observed, err := service.ServiceIngressInspect(ctx, epoch, item.session, item.id)
			if err != nil {
				var hostErr *runtimeipc.HostError
				if errors.As(err, &hostErr) && hostErr.Code == "malformed" {
					// A legacy host record with a duplicated ID stays uncertain;
					// it must not stall unrelated attached sessions.
					continue
				}
				return err
			}
			if observed == nil {
				continue
			}
			routedTask, routedSession, execute, release := route(ctx, observed.Request, true)
			if release != nil {
				if execute != nil && routedTask == task && routedSession == item.session {
					_, err = reportCompletedAgentAsk(ctx, db, task, namespace, instance, observed, func(outcome json.RawMessage) (bool, error) {
						record, err := service.ServiceResult(ctx, epoch, item.id, outcome)
						if err != nil {
							return false, err
						}
						var reported struct {
							Result any `json:"result"`
						}
						var accepted struct {
							Disposition struct {
								State  string `json:"state"`
								Result any    `json:"result"`
							} `json:"disposition"`
						}
						if json.Unmarshal(outcome, &reported) != nil || json.Unmarshal(record, &accepted) != nil {
							return false, errors.New("invalid reconciled ingress outcome")
						}
						return accepted.Disposition.State == "completed" && reflect.DeepEqual(accepted.Disposition.Result, reported.Result), nil
					})
				}
				release()
			}
			if err != nil {
				return err
			}
		}
		return nil
	})
}
