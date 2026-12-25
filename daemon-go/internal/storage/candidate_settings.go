package storage

import (
	"encoding/json"
	"errors"
	"reflect"
)

const ComposerDraftsSetting = "composer_drafts_experiment_enabled"

// SaveCandidateSettings persists only preferences implemented by the
// candidate. Reapply the supported change to the raw document so fields
// omitted from the public view survive the write.
func SaveCandidateSettings(path string, current, proposed []byte) (json.RawMessage, error) {
	codec := PartialDaemonSettingsCodec{}
	before, err := codec.PublicDocument(current)
	if err != nil {
		return nil, err
	}
	after, err := codec.PublicDocument(proposed)
	if err != nil {
		return nil, err
	}
	var existing, requested map[string]json.RawMessage
	if err := json.Unmarshal(before, &existing); err != nil {
		return nil, err
	}
	if err := json.Unmarshal(after, &requested); err != nil {
		return nil, err
	}
	setting := requested[ComposerDraftsSetting]
	delete(existing, ComposerDraftsSetting)
	delete(requested, ComposerDraftsSetting)
	if !reflect.DeepEqual(existing, requested) {
		return nil, errors.New("requested settings effects are unavailable")
	}
	// Decode into a fresh map to preserve exactly the fields from disk.
	var document map[string]json.RawMessage
	if err := json.Unmarshal(current, &document); err != nil {
		return nil, err
	}
	document[ComposerDraftsSetting] = setting
	updated, err := json.Marshal(document)
	if err != nil {
		return nil, err
	}
	if err := writeSettingsAtomic(path, updated); err != nil {
		return nil, err
	}
	return after, nil
}
