package storage

import (
	"context"
	"database/sql"
	"errors"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Each proof is captured while the caller owns that task's runtime gate. The
// database transaction revalidates it before any route can be certified.
type agentPromptRouteProof struct {
	link    StableLink
	runtime string
	epoch   uint64
}

type agentPromptRouteCertification struct {
	source                   agentPromptRouteProof
	target                   *agentPromptRouteProof // nil only for a different task with no route
	interruptQueueAllowed    bool                   // target was idle under its lifecycle gate
	sourceClean, targetClean bool
	same                     bool
	before, afterQueue       int64
	steerGuardWrites         int64
}

func (c *agentPromptRouteCertification) begin(ctx context.Context, conn *sql.Conn, source, target string) error {
	if c == nil || c.source.link.SessionID != source {
		return errors.New("agent prompt source route is unavailable")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil {
		return err
	}
	if !present {
		return errors.New("agent prompt route fences are unavailable")
	}
	check := func(proof agentPromptRouteProof, task string) (bool, error) {
		if proof.link.SessionID != task || proof.epoch == 0 {
			return false, errors.New("agent prompt route identity changed")
		}
		normal, err := wireuuid.Normalize(proof.runtime)
		if err != nil || normal != proof.runtime || normal == "00000000-0000-0000-0000-000000000000" {
			return false, errors.New("invalid agent prompt runtime")
		}
		stored, err := LoadStableLink(ctx, conn, task)
		if err != nil {
			return false, err
		}
		if stored == nil || *stored != proof.link || stored.Status != "live" {
			return false, errors.New("agent prompt route owner changed")
		}
		var state string
		var pending int
		err = conn.QueryRowContext(ctx, `SELECT state,checkpoint_pending FROM go_stable_daemon_routes WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND daemon_runtime_id=? AND controller_epoch=? AND write_fence_version=5`, task, proof.link.Namespace, proof.link.RuntimeInstance, proof.link.RuntimeSessionID, int64(proof.link.Generation), proof.runtime, strconv.FormatUint(proof.epoch, 10)).Scan(&state, &pending)
		if err != nil {
			return false, err
		}
		if pending != 0 || (state != "active" && state != "dirty") {
			return false, errors.New("agent prompt route requires reconciliation")
		}
		return state == "active", nil
	}
	c.sourceClean, err = check(c.source, source)
	if err != nil {
		return err
	}
	c.same = source == target
	if c.same {
		if c.target != nil && *c.target != c.source {
			return errors.New("agent prompt route proofs disagree")
		}
		c.targetClean = c.sourceClean
	} else if c.target != nil {
		c.targetClean, err = check(*c.target, target)
		if err != nil {
			return err
		}
	} else {
		var exists bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_daemon_routes WHERE task_id=? UNION ALL SELECT 1 FROM stable_runtime_links WHERE session_id=?)`, target, target).Scan(&exists); err != nil {
			return err
		}
		if exists {
			return errors.New("agent prompt target route is unavailable")
		}
	}
	return conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&c.before)
}

func (c *agentPromptRouteCertification) queueWritten(ctx context.Context, conn *sql.Conn) error {
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&c.afterQueue); err != nil {
		return err
	}
	want := int64(2)
	if c.targetClean {
		want++
	}
	if c.afterQueue-c.before != want {
		return errors.New("agent prompt queue had unexpected write effects")
	}
	return nil
}

func (c *agentPromptRouteCertification) finish(ctx context.Context, conn *sql.Conn) error {
	var after int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	want := int64(2) // admission and receipt
	if c.sourceClean && !c.same {
		want++
	} // receipt dirties the source route
	if after-c.afterQueue != want {
		return errors.New("agent prompt receipt had unexpected write effects")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil {
		return err
	}
	if !present {
		return errors.New("agent prompt route fences changed")
	}
	before := after
	count := int64(0)
	if c.sourceClean {
		if err = finishDaemonRouteWrite(ctx, conn, c.source.link, c.source.epoch, false); err != nil {
			return err
		}
		count++
	}
	if !c.same && c.target != nil && c.targetClean {
		if err = finishDaemonRouteWrite(ctx, conn, c.target.link, c.target.epoch, false); err != nil {
			return err
		}
		count++
	}
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	if after-before != count {
		return errors.New("agent prompt route certification had unexpected write effects")
	}
	return nil
}
