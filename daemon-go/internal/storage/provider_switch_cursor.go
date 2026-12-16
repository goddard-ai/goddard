package storage

import (
	"errors"
	"reflect"
)

// switchProviderCursors plans the cursor portion of a provider switch. Its
// inputs are the validated, canonical representations produced by the cursor
// decoders. The caller must still fence the session and persist the complete
// transition; this function does not modify the input maps or slices.
func switchProviderCursors(target string, current map[string]any, suspended []map[string]any, requested map[string]any, antigravityACP bool, boundary map[string]any) (map[string]any, []map[string]any, bool, error) {
	var targetEntry map[string]any
	for _, entry := range suspended {
		if entry["provider"] == target {
			targetEntry = entry
			break
		}
	}
	if requested != nil && (requested["provider"] != target || targetEntry == nil || !reflect.DeepEqual(targetEntry["cursor"], requested)) {
		return nil, nil, false, errors.New("the target provider's resume cursor changed")
	}
	resume := requested
	if target == "antigravity" && !antigravityACP {
		resume = nil
	}
	restarted := targetEntry != nil && resume == nil
	var result []map[string]any
	for _, entry := range suspended {
		if entry["provider"] != target {
			result = append(result, entry)
		}
	}
	if current != nil && current["provider"] != target && (current["provider"] != "antigravity" || antigravityACP) {
		provider := current["provider"]
		kept := result[:0]
		for _, entry := range result {
			if entry["provider"] != provider {
				kept = append(kept, entry)
			}
		}
		result = append(kept, map[string]any{"provider": provider, "cursor": current, "boundary": boundary})
	}
	return resume, result, restarted, nil
}
