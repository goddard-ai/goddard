package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"net"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// recoverSettledAgentSteerReports finds attempted and settled requests which
// may no longer appear in ServiceDrain. It only observes original commands;
// it never dispatches prepared work. Each pass is bounded.
func (m *StableRuntimeManager) recoverSettledAgentSteerReports(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, publish func(string, string, string, string, json.RawMessage) error, release func(string, string, string), cursor *string, requireBinding ...bool) error {
	if m == nil || m.live == nil || m.live.db == nil || controller == nil || service == nil || publish == nil || cursor == nil || len(requireBinding) > 1 {
		return errors.New("agent steer report recovery is unavailable")
	}
	if !service.SupportsCapability("service-ingress-inspect-v1") {
		return nil
	}
	var exists bool
	if err := m.live.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&exists); err != nil || !exists {
		return err
	}
	var reports bool
	if err := m.live.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_reports')`).Scan(&reports); err != nil {
		return err
	}
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	var claims, expirations bool
	if err := m.live.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_route_claims')`).Scan(&claims); err != nil {
		return err
	}
	if err := m.live.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_expirations')`).Scan(&expirations); err != nil {
		return err
	}
	query := `SELECT i.request_id,i.source_task,i.target_task,i.source_session,i.source_generation,i.epoch,i.phase FROM go_stable_agent_steer_intents i WHERE i.namespace=? AND i.runtime_instance=? AND (i.epoch=?`
	if claims {
		query += ` OR EXISTS(SELECT 1 FROM go_stable_agent_steer_route_claims c WHERE c.request_id=i.request_id AND c.claimed_epoch=?)`
	}
	query += `) AND i.phase IN ('prepared','attempting','recorded') AND (i.phase!='prepared' OR CAST(i.deadline_ms AS INTEGER)<=?) AND i.request_id>?`
	if reports {
		query += ` AND NOT EXISTS(SELECT 1 FROM go_stable_agent_steer_reports r WHERE r.request_id=i.request_id)`
	}
	if expirations {
		query += ` AND NOT EXISTS(SELECT 1 FROM go_stable_agent_steer_expirations x WHERE x.request_id=i.request_id)`
	}
	query += ` ORDER BY i.request_id LIMIT 16`
	args := []any{namespace, instance, strconv.FormatUint(epoch, 10)}
	if claims {
		args = append(args, strconv.FormatUint(epoch, 10))
	}
	args = append(args, time.Now().UnixMilli(), *cursor)
	rows, err := m.live.db.QueryContext(ctx, query, args...)
	if err != nil {
		return err
	}
	type item struct {
		id, source, target, session, epoch, phase string
		generation                                int64
	}
	var items []item
	for rows.Next() {
		var v item
		if err = rows.Scan(&v.id, &v.source, &v.target, &v.session, &v.generation, &v.epoch, &v.phase); err != nil {
			rows.Close()
			return err
		}
		items = append(items, v)
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil {
		return err
	}
	if len(items) == 0 {
		*cursor = ""
		return nil
	}
	for _, v := range items {
		*cursor = v.id
		if v.generation < 0 {
			continue
		}
		err = controller.WithIngressControl(ctx, func() error {
			if len(requireBinding) == 1 && requireBinding[0] {
				if e := m.armExistingAgentSteerFenceUnderControl(ctx, controller); e != nil {
					return e
				}
				conn, e := m.live.db.Conn(ctx)
				if e != nil {
					return e
				}
				e = validateAgentSteerCompatibilityBinding(ctx, conn, controller, v.id)
				_ = conn.Close()
				if e != nil {
					return e
				}
			}
			ref := runtimeipc.SessionRef{SessionID: v.session, Generation: uint64(v.generation)}
			observed, e := service.ServiceIngressInspect(ctx, epoch, ref, v.id)
			if e != nil || observed == nil {
				return e
			}
			if v.phase == "prepared" && uint64(time.Now().UnixMilli()) < observed.Request.DeadlineMS {
				return nil
			}
			if v.epoch != strconv.FormatUint(epoch, 10) {
				if e = m.takeoverAgentSteerUnderControl(ctx, controller, service, v.source, v.target, observed.Request); e != nil {
					return e
				}
			}
			if v.phase == "prepared" {
				return m.expirePreparedAgentSteerUnderControl(ctx, controller, service, v.source, v.target, observed.Request)
			}
			conn, e := m.live.db.Conn(ctx)
			if e != nil {
				return e
			}
			current, e := loadAgentSteerForRequest(ctx, conn, v.source, v.target, namespace, instance, epoch, observed.Request)
			_ = conn.Close()
			if e != nil || current == nil || !oneOf(current.phase, "attempting", "recorded") || !observed.Forwarded {
				return errors.New("agent steer scan requires an attempted request")
			}
			var disposition struct {
				State string `json:"state"`
			}
			if json.Unmarshal(observed.Disposition, &disposition) != nil || (!current.settled && !oneOf(disposition.State, "forwarded", "uncertain")) {
				return errors.New("agent steer scan host outcome changed")
			}
			return m.recoverAttemptedAgentSteerUnderControl(ctx, controller, service, v.source, v.target, observed.Request, current, publish, release)
		})
		if errors.Is(err, ErrAgentPromptScheduleUnavailable) || errors.Is(err, errAgentPromptGateBusy) || errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			var network net.Error
			var host *runtimeipc.HostError
			if ctx.Err() != nil || errors.As(err, &network) || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || (errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unauthorized")) {
				return err
			}
			// A stale, expired or malformed individual record must not stop
			// recovery for unrelated requests; its fence remains in place.
			continue
		}
	}
	return nil
}
