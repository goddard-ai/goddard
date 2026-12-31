//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// DecodeOperation decodes the Rust ResourceOperation wire representation.
// Authentication, daemon-only operation checks and turn ownership remain the
// caller's responsibility; decoding does not authorize or execute an action.
func DecodeOperation(raw []byte) (Operation, error) {
	var result Operation
	head, err := object(raw, schema{"action": {textField, true, false}}, false)
	if err != nil {
		return result, err
	}
	if err = json.Unmarshal(head["action"], &result.Action); err != nil {
		return Operation{}, err
	}
	fields := schema{"action": {textField, true, false}}
	switch result.Action {
	case "acquire":
		fields["resources"] = fieldSpec{resourceSetField, true, false}
		fields["purpose"] = fieldSpec{textField, true, false}
		fields["holder_pid"] = fieldSpec{u32Field, true, false}
		fields["wait_seconds"] = fieldSpec{u32Field, false, false}
		fields["parent"] = fieldSpec{uuidField, false, true}
		result.WaitSeconds = 600
	case "admission":
		fields["id"] = fieldSpec{uuidField, true, false}
		fields["resources"] = fieldSpec{resourceSetField, true, false}
		fields["purpose"] = fieldSpec{textField, true, false}
		fields["claim"] = fieldSpec{admissionField, true, false}
	case "attach", "finish", "reanchor":
		fields["id"] = fieldSpec{uuidField, true, false}
		name := map[string]string{"attach": "workload_pid", "finish": "holder_pid", "reanchor": "owner_pid"}[result.Action]
		fields[name] = fieldSpec{u32Field, true, false}
	case "release", "cancel", "lease_status":
		fields["id"] = fieldSpec{uuidField, true, false}
	case "status":
		fields["id"] = fieldSpec{uuidField, false, true}
	default:
		return Operation{}, errors.New("unknown resource operation")
	}
	validated, err := object(raw, fields, true)
	if err != nil {
		return Operation{}, err
	}
	var wire struct {
		ID          *string     `json:"id"`
		Resources   ResourceSet `json:"resources"`
		Purpose     string      `json:"purpose"`
		HolderPID   uint32      `json:"holder_pid"`
		WorkloadPID uint32      `json:"workload_pid"`
		OwnerPID    uint32      `json:"owner_pid"`
		WaitSeconds *uint32     `json:"wait_seconds"`
		Parent      *string     `json:"parent"`
	}
	if err = json.Unmarshal(raw, &wire); err != nil {
		return Operation{}, err
	}
	result.Resources, result.Purpose = wire.Resources, wire.Purpose
	result.HolderPID, result.WorkloadPID, result.OwnerPID = wire.HolderPID, wire.WorkloadPID, wire.OwnerPID
	if wire.WaitSeconds != nil {
		result.WaitSeconds = *wire.WaitSeconds
	}
	if wire.ID != nil {
		result.ID, err = wireuuid.Normalize(*wire.ID)
		if err != nil {
			return Operation{}, err
		}
	}
	if wire.Parent != nil {
		result.Parent, err = wireuuid.Normalize(*wire.Parent)
		if err != nil {
			return Operation{}, err
		}
	}
	if result.Action == "admission" {
		claim, err := decodeAdmission(validated["claim"])
		if err != nil {
			return Operation{}, err
		}
		result.Claim = *claim // The operation schema rejects a null claim.
	}
	return result, nil
}

// DecodeResourceSet fills Rust's serde defaults before request fingerprinting.
// Preserve the caller's ordering here. Admission normalizes its own copy.
func DecodeResourceSet(raw json.RawMessage) (ResourceSet, error) {
	set := ResourceSet{Exclusive: []string{}}
	if _, err := object(raw, resourceSetSchema, true); err != nil {
		return ResourceSet{}, err
	}
	if err := json.Unmarshal(raw, &set); err != nil {
		return ResourceSet{}, err
	}
	return set, nil
}

// ValidateAdmission checks policy without observing devices or reserving
// capacity. The scheduler still checks the current policy at dispatch.
func (b *Broker) ValidateAdmission(set ResourceSet) error {
	if emptyResources(set) {
		return nil
	}
	policy, err := b.Policy()
	if err != nil {
		return err
	}
	_, err = validateResources(set, policy, true)
	return err
}
