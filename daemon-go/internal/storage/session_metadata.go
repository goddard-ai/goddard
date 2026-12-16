package storage

import (
	"bytes"
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type runtimeCursor struct {
	RuntimeID string `json:"runtime_id"`
	Epoch     string `json:"epoch"`
	Sequence  uint64 `json:"sequence"`
}
type configActivation struct {
	Generation uint64 `json:"generation"`
	Revision   uint64 `json:"revision"`
}
type planningLabel struct {
	Key  string            `json:"key"`
	Args map[string]string `json:"args,omitempty"`
}
type sessionPlanning struct {
	PlanFile    string        `json:"planFile"`
	Idea        string        `json:"idea"`
	Label       planningLabel `json:"label"`
	FinalizedAt *uint64       `json:"finalizedAt,omitempty"`
}
type taskWorkActivity struct {
	At           uint64  `json:"at"`
	Landed       bool    `json:"landed"`
	LandConflict *string `json:"land_conflict,omitempty"`
}

// Rust ignores malformed optional projection columns rather than dropping the
// task. These helpers preserve that behavior while checking required fields.
func decodeRuntimeCursor(raw string) *runtimeCursor {
	fields, err := strictFields([]byte(raw), "runtime_id", "epoch", "sequence")
	if err != nil {
		return nil
	}
	var v struct {
		RuntimeID *string `json:"runtime_id"`
		Epoch     *string `json:"epoch"`
		Sequence  *uint64 `json:"sequence"`
	}
	if json.Unmarshal(filteredJSON(fields), &v) != nil || v.RuntimeID == nil || v.Epoch == nil || v.Sequence == nil {
		return nil
	}
	id, err := wireuuid.Normalize(*v.RuntimeID)
	if err != nil {
		return nil
	}
	epoch, err := wireuuid.Normalize(*v.Epoch)
	if err != nil {
		return nil
	}
	return &runtimeCursor{id, epoch, *v.Sequence}
}
func decodeActivation(raw string) *configActivation {
	fields, err := strictFields([]byte(raw), "generation", "revision")
	if err != nil {
		return nil
	}
	var v struct {
		Generation *uint64 `json:"generation"`
		Revision   *uint64 `json:"revision"`
	}
	if json.Unmarshal(filteredJSON(fields), &v) != nil || v.Generation == nil || v.Revision == nil {
		return nil
	}
	return &configActivation{*v.Generation, *v.Revision}
}
func decodePlanning(raw string) *sessionPlanning {
	fields, err := strictFields([]byte(raw), "planFile", "idea", "label", "finalizedAt")
	if err != nil {
		return nil
	}
	labelFields, err := strictFields(fields["label"], "key", "args")
	if err != nil {
		return nil
	}
	fields["label"] = filteredJSON(labelFields)
	var v struct {
		PlanFile *string `json:"planFile"`
		Idea     *string `json:"idea"`
		Label    *struct {
			Key  *string           `json:"key"`
			Args map[string]string `json:"args"`
		} `json:"label"`
		FinalizedAt *uint64 `json:"finalizedAt"`
	}
	if json.Unmarshal(filteredJSON(fields), &v) != nil || v.PlanFile == nil || v.Idea == nil || v.Label == nil || v.Label.Key == nil {
		return nil
	}
	// The args field defaults when absent, but a present null is invalid in Rust.
	var obj map[string]json.RawMessage
	var label map[string]json.RawMessage
	if json.Unmarshal([]byte(raw), &obj) != nil || json.Unmarshal(obj["label"], &label) != nil {
		return nil
	}
	if args, ok := label["args"]; ok {
		if bytes.Equal(bytes.TrimSpace(args), []byte("null")) || !wirejson.ValidSurrogates(args) {
			return nil
		}
		var entries map[string]json.RawMessage
		if json.Unmarshal(args, &entries) != nil || entries == nil {
			return nil
		}
		for _, value := range entries {
			if bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
				return nil
			}
			var text string
			if json.Unmarshal(value, &text) != nil {
				return nil
			}
		}
	}
	return &sessionPlanning{PlanFile: *v.PlanFile, Idea: *v.Idea, Label: planningLabel{Key: *v.Label.Key, Args: v.Label.Args}, FinalizedAt: v.FinalizedAt}
}
func decodeWorkActivity(raw string) *taskWorkActivity {
	fields, err := strictFields([]byte(raw), "at", "landed", "land_conflict")
	if err != nil {
		return nil
	}
	var v struct {
		At           *uint64 `json:"at"`
		Landed       *bool   `json:"landed"`
		LandConflict *string `json:"land_conflict"`
	}
	if json.Unmarshal(filteredJSON(fields), &v) != nil || v.At == nil || v.Landed == nil {
		return nil
	}
	if v.LandConflict != nil && *v.LandConflict != "pending" && *v.LandConflict != "resolving" {
		return nil
	}
	return &taskWorkActivity{*v.At, *v.Landed, v.LandConflict}
}
