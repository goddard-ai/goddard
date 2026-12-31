//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"sync"
	"time"
)

var planBlockerDetails = map[string]string{
	"runtimeAuthentication": "Implementation blocked: runtime authentication failed; plan location and permission were not evaluated. Recover the runtime, then retry this binding.",
	"runtimeUnavailable":    "Implementation blocked: plan delivery could not be confirmed. Recover the runtime, then retry.",
	"artifactInaccessible":  "Implementation blocked: the complete approved content could not be delivered or recorded. Repair delivery, then retry the same binding.",
	"integrity":             "Implementation blocked: the approved revision could not be verified. Restore the approved copy, then retry.",
	"accessDenied":          "Implementation blocked: required material access denied after authentication. Restore legitimate access or explicitly share the material, then retry.",
}

type planBlocker struct {
	task    string
	ready   deliveryReadiness
	failure PlanBindingError
}

// The route lock serializes the observer. Hand only body-free reports to the
// scheduler so projection never waits on a roster transaction.
type PlanBlockers struct{ pending sync.Map }

func (b *PlanBlockers) Observer(d *PlanDelivery) func(string, json.RawMessage) bool {
	if d == nil {
		return nil
	}
	task, ready := d.record.Receipt.Assignment, d.deliveredReadiness()
	prefix := "PLAN-BLOCKER " + ready.Attempt + " " + ready.Runtime + " "
	var line strings.Builder
	overflow := false
	report := func(kind string) bool {
		detail, ok := planBlockerDetails[kind]
		if ok {
			b.pending.LoadOrStore(ready.Attempt, planBlocker{task, ready, PlanBindingError{Kind: kind, Detail: detail}})
		}
		return ok
	}
	finish := func() bool {
		text := strings.TrimSpace(line.String())
		line.Reset()
		skip := overflow
		overflow = false
		return !skip && strings.HasPrefix(text, prefix) && report(text[len(prefix):])
	}
	return func(event string, payload json.RawMessage) bool {
		switch event {
		case "processExited":
			return report("runtimeUnavailable")
		case "turnStarted", "turnFinished":
			return finish()
		case "textDelta":
			var delta string
			if json.Unmarshal(payload, &delta) != nil {
				return false
			}
			for len(delta) > 0 {
				part, rest, complete := strings.Cut(delta, "\n")
				if line.Len()+len(part) > 64<<10 {
					overflow = true
				}
				if !overflow {
					line.WriteString(part)
				}
				if complete && finish() {
					return true
				}
				delta = rest
			}
		}
		return false
	}
}

func (b *PlanBlockers) Flush(ctx context.Context, db *sql.DB, gate *PromptAuthorityGate) error {
	var result error
	b.pending.Range(func(key, value any) bool {
		done, err := value.(planBlocker).persist(ctx, db, gate)
		if err != nil {
			result = errors.Join(result, err)
		} else if done {
			b.pending.Delete(key)
		}
		return ctx.Err() == nil
	})
	return result
}

func (p planBlocker) persist(ctx context.Context, db *sql.DB, gate *PromptAuthorityGate) (bool, error) {
	lease, err := gate.TryObserve()
	if err != nil {
		return false, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	done := true
	mirror := false
	err = queueAttemptTransaction(ctx, conn, func() error {
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil || len(raw) == 0 {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		employees, err := continuityArray(state, "employees")
		if err != nil {
			return err
		}
		for i, entry := range employees {
			employee, err := continuityObject(entry)
			if err != nil {
				return err
			}
			id, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return err
			}
			if id != p.task {
				continue
			}
			// A fast provider can finish before launch confirmation commits.
			if string(employee["state"]) == `"dispatching"` {
				done = false
				return nil
			}
			changed, err := p.apply(employee, time.Now().Unix())
			if err != nil {
				return err
			}
			var ready deliveryReadiness
			mirror = json.Unmarshal(employee["planReadiness"], &ready) == nil && ready.Attempt == p.ready.Attempt && ready.Runtime == p.ready.Runtime && ready.Phase == "blocked" && ready.Failure != nil && *ready.Failure == p.failure
			if !changed {
				return nil
			}
			employees[i], err = json.Marshal(employee)
			if err != nil {
				return err
			}
			state["employees"], err = json.Marshal(employees)
			if err != nil {
				return err
			}
			return saveRosterObservation(ctx, lease, conn, state, revision)
		}
		return nil
	})
	if err == nil && mirror {
		err = p.markReceiptBlocked(lease.owner.Root())
	}
	return done, err
}

// The roster is authoritative. Keep the controller receipt readable by Rust
// even when the approved artifact itself has become inaccessible. Never
// rewrite a replacement attempt or discard pending briefs.
func (p planBlocker) markReceiptBlocked(root string) error {
	dir, err := bossDirectory(root, "plan-delivery/"+p.task, false)
	if err != nil {
		return err
	}
	defer dir.Close()
	record, err := loadPlanRecord(dir, root, p.task)
	if err != nil {
		return err
	}
	r := &record.Receipt
	if r.Attempt != p.ready.Attempt || r.Runtime != p.ready.Runtime || r.Phase == "blocked" {
		return nil
	}
	if r.Phase != "delivered" || !r.Delivered || len(record.Withheld) != 0 {
		return errors.New("unexpected plan receipt while recording blocker")
	}
	cause := map[string]string{
		"bindingChanged":        "Required-plan authority changed; existing work is retained. The next attempt redelivers the complete approved revision.",
		"runtimeAuthentication": "plan runtime authentication failed: employee report",
		"runtimeUnavailable":    "plan runtime unavailable: employee report",
		"artifactInaccessible":  "plan artifact inaccessible: employee report",
		"integrity":             "plan integrity failure: employee report",
		"accessDenied":          "plan access denied: employee report",
	}[p.failure.Kind]
	r.Phase, r.Failure = "blocked", &cause
	d := PlanDelivery{root: root, record: record}
	return d.save(false)
}

func (p planBlocker) apply(employee planFields, now int64) (bool, error) {
	var ready deliveryReadiness
	var binding PlanBinding
	if string(employee["state"]) != `"working"` || string(employee["expired"]) == "true" || string(employee["assignmentKind"]) == `"research"` || json.Unmarshal(employee["planBinding"], &binding) != nil || binding != p.ready.Binding || json.Unmarshal(employee["planReadiness"], &ready) != nil || ready != p.ready {
		return false, nil
	}
	notices, err := continuityArray(employee, "planBlockers")
	if err != nil {
		return false, err
	}
	for _, raw := range notices {
		var notice struct{ ID string }
		if err = json.Unmarshal(raw, &notice); err != nil {
			return false, err
		}
		if notice.ID == ready.Attempt {
			return false, nil
		}
	}
	notice, err := json.Marshal(map[string]any{"id": ready.Attempt, "attempt": ready.Attempt, "runtimeGeneration": ready.Runtime, "binding": binding, "error": p.failure, "recordedAt": now, "supervisorNotifiedAt": nil})
	if err != nil {
		return false, err
	}
	ready.Phase, ready.Failure = "blocked", &p.failure
	employee["planReadiness"], _ = json.Marshal(ready)
	employee["blocker"], _ = json.Marshal(p.failure.Detail)
	employee["planBlockers"], err = json.Marshal(append(notices, notice))
	return true, err
}
