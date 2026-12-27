package storage

import (
	"bytes"
	"encoding/json"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

// codexPlanUsage projects the rolling app-server snapshot; reset credits are
// absent so clients can retain the separate account-fetch value.
func codexPlanUsage(raw json.RawMessage) map[string]any {
	var params map[string]any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&params) != nil {
		return nil
	}
	snapshot, _ := params["rateLimits"].(map[string]any)
	var windows []map[string]any
	for _, key := range []string{"primary", "secondary"} {
		window, _ := snapshot[key].(map[string]any)
		number, ok := window["usedPercent"].(json.Number)
		if !ok {
			continue
		}
		percent, err := number.Float64()
		if err != nil || math.IsNaN(percent) || math.IsInf(percent, 0) {
			continue
		}
		if percent < 0 {
			percent = 0
		}
		if percent > 100 {
			percent = 100
		}
		minutes, validMinutes := codexInt64(window["windowDurationMins"])
		label, translation := usage.WindowLabel(minutes, validMinutes)
		var resets any
		if value, ok := codexInt64(window["resetsAt"]); ok {
			resets = value
		}
		windows = append(windows, map[string]any{"label": label, "labelI18n": translation, "percent": percent, "resetsAt": resets})
	}
	if len(windows) == 0 {
		return nil
	}
	plan := usage.OpenAIPlanLabel(snapshot["planType"])
	return map[string]any{"planLabel": plan, "windows": windows}
}
func codexInt64(value any) (int64, bool) {
	if number, ok := value.(json.Number); ok {
		value, err := number.Int64()
		return value, err == nil
	}
	return 0, false
}
