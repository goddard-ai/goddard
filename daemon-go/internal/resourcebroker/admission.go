package resourcebroker

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type admissionBlocker struct {
	Kind   string  `json:"kind"`
	Used   *uint32 `json:"used,omitempty"`
	Limit  *uint32 `json:"limit,omitempty"`
	Detail string  `json:"detail,omitempty"`
}
type admissionOutcome struct {
	ID       string
	Granted  bool
	Blockers []admissionBlocker
}

// decodeAdmission ignores future fields without allowing their spelling to
// override a known field through encoding/json's case-insensitive matching.
func decodeAdmission(raw json.RawMessage) (*admissionOwner, error) {
	if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, nil
	}
	fields, err := object(raw, admissionSchema, false)
	if err != nil {
		return nil, err
	}
	for key := range fields {
		if _, ok := admissionSchema[key]; !ok {
			delete(fields, key)
		}
	}
	data, err := json.Marshal(fields)
	if err != nil {
		return nil, err
	}
	var claim admissionOwner
	if err = json.Unmarshal(data, &claim); err != nil {
		return nil, err
	}
	claim.Daemon, err = wireuuid.Normalize(claim.Daemon)
	if err != nil {
		return nil, err
	}
	return &claim, nil
}

func admissionBlockers(request resourceSet, claim admissionOwner, task string, rows []reservation, policy resourcePolicy, obs observation) []admissionBlocker {
	var used uint32
	for _, r := range rows {
		if r.Task != task && r.GrantedAt != nil && !r.Released && !r.Cancelled && r.Admission != nil && r.Admission.Daemon == claim.Daemon && r.Admission.Provider == claim.Provider && r.Admission.Model == claim.Model {
			used++
		}
	}
	limit := claim.LiveLimit
	if claim.AllowBurst {
		limit = claim.HardCap
	}
	var blockers []admissionBlocker
	if used >= limit {
		blockers = append(blockers, admissionBlocker{Kind: "modelLimit", Used: &used, Limit: &limit})
	}
	if blocked(request, rows, policy, obs, task, 0) {
		blockers = append(blockers, admissionBlocker{Kind: "hostResources", Detail: "host capacity is occupied"})
	} else if !claim.SkipWaitOrder && blocked(request, rows, policy, obs, task, len(rows)) {
		blockers = append(blockers, admissionBlocker{Kind: "hostResources", Detail: "an earlier resource request is waiting for the same capacity"})
	}
	return blockers
}

func applyAdmission(rows []reservation, op brokerOperation, policy resourcePolicy, obs observation, now uint64) ([]reservation, admissionOutcome, error) {
	var outcome admissionOutcome
	task, err := wireuuid.Normalize(op.task)
	if err != nil {
		return nil, outcome, err
	}
	id, err := wireuuid.Normalize(op.id)
	if err != nil {
		return nil, outcome, err
	}
	claim := op.claim
	claim.Daemon, err = wireuuid.Normalize(claim.Daemon)
	if err != nil {
		return nil, outcome, err
	}
	outcome.ID = id
	for _, r := range rows {
		if r.ID == id && r.Task == task {
			if r.Cancelled || r.Released {
				return nil, admissionOutcome{}, fmt.Errorf("admission ticket %s was already released", id)
			}
			return rows, outcome, nil
		}
	}
	resources, err := validateResources(op.resources, policy, true)
	if err != nil {
		return nil, admissionOutcome{}, err
	}
	if strings.TrimSpace(claim.Provider) == "" || strings.TrimSpace(claim.Model) == "" {
		return nil, admissionOutcome{}, errors.New("admission claims need a resolved provider and model")
	}
	if claim.LiveLimit > claim.HardCap {
		return nil, admissionOutcome{}, errors.New("admission claim live limit cannot exceed its hard cap")
	}
	if strings.TrimSpace(op.purpose) == "" || len(op.purpose) > 512 {
		return nil, admissionOutcome{}, errors.New("purpose must contain 1–512 bytes")
	}
	outcome.Blockers = admissionBlockers(resources, claim, task, rows, policy, obs)
	if len(outcome.Blockers) == 0 {
		pid := uint32(os.Getpid())
		granted := now
		rows = append(rows, reservation{origin: -1, ID: id, Task: task, Purpose: op.purpose, Resources: resources, HolderPID: pid, DaemonPID: pid, RequestedAt: now, Deadline: now, GrantedAt: &granted, Admission: &claim})
	}
	return rows, outcome, nil
}
