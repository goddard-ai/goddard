package backend

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func parseDeliverable(kind string, raw json.RawMessage) (boss.DeliverableOperation, error) {
	op := boss.DeliverableOperation{Kind: kind}
	if kind == "publishDeliverable" {
		fields, err := bossOperationFields(raw, "type", "path", "name", "reference")
		if err != nil {
			return op, err
		}
		var path *string
		if json.Unmarshal(fields["path"], &path) != nil || path == nil {
			return op, errors.New("invalid deliverable path")
		}
		op.Path = *path
		if name := fields["name"]; name != nil && json.Unmarshal(name, &op.Name) != nil {
			return op, errors.New("invalid deliverable name")
		}
		if ref := fields["reference"]; ref != nil {
			if string(ref) != "true" && string(ref) != "false" {
				return op, errors.New("invalid deliverable reference")
			}
			op.Reference = string(ref) == "true"
		}
		return op, nil
	}
	key := map[string]string{"pinDeliverable": "pinned", "sweepDeliverable": "dormant", "archiveDeliverable": "archived"}[kind]
	keys := []string{"type", "id"}
	if key != "" {
		keys = append(keys, key)
	}
	fields, err := bossOperationFields(raw, keys...)
	if err != nil {
		return op, err
	}
	if json.Unmarshal(fields["id"], &op.ID) != nil {
		return op, errors.New("invalid deliverable id")
	}
	op.ID, err = wireuuid.Normalize(op.ID)
	if err != nil {
		return op, err
	}
	if key != "" {
		value := string(fields[key])
		if value != "true" && value != "false" {
			return op, errors.New("invalid deliverable flag")
		}
		op.Value = value == "true"
	}
	return op, nil
}
