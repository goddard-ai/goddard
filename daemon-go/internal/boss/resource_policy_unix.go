//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

type modelLimit struct {
	Provider  string `json:"provider"`
	Model     string `json:"model"`
	LiveLimit uint32 `json:"liveLimit"`
	HardCap   uint32 `json:"hardCap"`
}

type resourcePolicy struct {
	Revision    uint64                         `json:"revision"`
	ModelLimits []modelLimit                   `json:"modelLimits"`
	Host        *resourcebroker.ResourcePolicy `json:"host,omitempty"`
}

func parseResourcePolicy(raw json.RawMessage) (resourcePolicy, error) {
	var next resourcePolicy
	fields, err := continuityObject(raw)
	if err != nil {
		return next, err
	}
	expected, err := continuityRequired[uint64](fields, "expectedRevision")
	if err != nil || expected == math.MaxUint64 {
		return next, errors.New("invalid resource policy revision")
	}
	next.Revision = expected + 1
	limits, err := continuityRequired[[]json.RawMessage](fields, "modelLimits")
	if err != nil {
		return next, err
	}
	next.ModelLimits = make([]modelLimit, len(limits))
	for i, item := range limits {
		rule, err := continuityObject(item)
		if err != nil {
			return next, err
		}
		r := &next.ModelLimits[i]
		if r.Provider, err = continuityRequired[string](rule, "provider"); err != nil {
			return next, err
		}
		if _, err = admissionProvider(r.Provider); err != nil {
			return next, err
		}
		if r.Provider == "openCode2" {
			r.Provider = "openCode"
		}
		if r.Model, err = continuityRequired[string](rule, "model"); err != nil || strings.TrimSpace(r.Model) == "" {
			return next, errors.New("model limit rules need a model id")
		}
		if r.LiveLimit, err = continuityRequired[uint32](rule, "liveLimit"); err != nil {
			return next, err
		}
		if r.HardCap, err = continuityRequired[uint32](rule, "hardCap"); err != nil {
			return next, err
		}
		if r.LiveLimit > r.HardCap {
			return next, fmt.Errorf("%s / %s liveLimit cannot exceed hardCap", r.Provider, r.Model)
		}
	}
	if continuityPresent(fields["host"]) {
		host, err := decodeHostPolicy(fields["host"])
		if err != nil {
			return next, err
		}
		next.Host = &host
	}
	return next, nil
}

// SetResourcePolicy holds the same authority gate as admission. Commit the
// desired policy first so a failed broker write can be retried on activation.
func (g *PromptAuthorityGate) SetResourcePolicy(ctx context.Context, db *sql.DB, broker *resourcebroker.Broker, caller string, raw json.RawMessage, fresh func() (json.RawMessage, error)) (json.RawMessage, error) {
	next, err := parseResourcePolicy(raw)
	if err != nil {
		return nil, err
	}
	policy, err := json.Marshal(next)
	if err != nil {
		return nil, err
	}
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	err = queueAttemptTransaction(ctx, conn, func() error {
		if caller != "" {
			if err := lease.EnsureBossAuthorityInTransaction(ctx, conn, caller, "only the boss or a human can set the resource policy"); err != nil {
				return err
			}
		}
		current, rev, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		expected := &rev
		if len(current) == 0 {
			if caller != "" || fresh == nil {
				return errors.New("Boss state is unavailable")
			}
			current, err = fresh()
			if err != nil {
				return err
			}
			expected = nil
		}
		state, err := continuityObject(current)
		if err != nil {
			return err
		}
		var have uint64
		if continuityPresent(state["resourcePolicy"]) {
			prior, err := continuityObject(state["resourcePolicy"])
			if err != nil {
				return err
			}
			if _, ok := prior["revision"]; ok {
				have, err = continuityRequired[uint64](prior, "revision")
				if err != nil {
					return err
				}
			}
		}
		if have != next.Revision-1 {
			return fmt.Errorf("resource policy revision mismatch: expected %d, have %d", next.Revision-1, have)
		}
		state["resourcePolicy"] = policy
		if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
			return err
		}
		encoded, err := json.Marshal(state)
		if err != nil {
			return err
		}
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, expected, encoded)
		return err
	})
	if err != nil {
		return nil, err
	}
	if next.Host != nil {
		if err = broker.SetPolicy(*next.Host); err != nil {
			return nil, fmt.Errorf("resource policy saved but host update requires reconciliation: %w", err)
		}
	}
	return policy, nil
}
