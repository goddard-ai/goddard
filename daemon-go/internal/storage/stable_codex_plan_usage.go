package storage

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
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
		label, translation := codexUsageWindowLabel(minutes, validMinutes)
		var resets any
		if value, ok := codexInt64(window["resetsAt"]); ok {
			resets = value
		}
		windows = append(windows, map[string]any{"label": label, "labelI18n": translation, "percent": percent, "resetsAt": resets})
	}
	if len(windows) == 0 {
		return nil
	}
	var plan any
	if value, ok := snapshot["planType"].(string); ok {
		switch value {
		case "free", "free_workspace", "guest":
			plan = "Free"
		case "go":
			plan = "Go"
		case "plus":
			plan = "Plus"
		case "pro":
			plan = "Pro (20x)"
		case "prolite", "pro_lite":
			plan = "Pro (5x)"
		case "team":
			plan = "Team"
		case "business", "self_serve_business_usage_based":
			plan = "Business"
		case "enterprise", "ent26", "enterprise_cbp_usage_based":
			plan = "Enterprise"
		case "edu", "education", "k12":
			plan = "Edu"
		}
	}
	return map[string]any{"planLabel": plan, "windows": windows}
}
func codexInt64(value any) (int64, bool) {
	if number, ok := value.(json.Number); ok {
		value, err := number.Int64()
		return value, err == nil
	}
	return 0, false
}
func codexUsageWindowLabel(minutes int64, valid bool) (string, map[string]any) {
	if !valid || minutes <= 0 {
		return "Usage limit", map[string]any{"key": "usage.usage_limit"}
	}
	if minutes == 7*24*60 {
		return "Weekly limit", map[string]any{"key": "usage.weekly_limit"}
	}
	unit, key, suffix := int64(60), "usage.hour_limit", "-hour limit"
	if minutes >= 24*60 {
		unit, key, suffix = 24*60, "usage.day_limit", "-day limit"
	}
	count := minutes / unit
	if minutes%unit != 0 {
		count++
	}
	value := fmt.Sprint(count)
	return value + suffix, map[string]any{"key": key, "args": map[string]string{"count": value}}
}
