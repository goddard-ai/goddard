package usage

import (
	"encoding/json"
	"math"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func appendPlanWindow(rows []object, value any, reset, key string, args map[string]string) []object {
	number, ok := value.(json.Number)
	if !ok {
		return rows
	}
	percent, err := number.Float64()
	if err != nil || math.IsNaN(percent) || math.IsInf(percent, 0) {
		return rows
	}
	var stamp any
	if date, err := time.Parse(time.RFC3339, reset); err == nil {
		stamp = date.Unix()
	}
	key = "usage." + key
	translation := object{"key": key}
	if len(args) > 0 {
		translation["args"] = args
	}
	return append(rows, object{"label": localization.Render(key, args), "labelI18n": translation, "percent": min(100, max(0, percent)), "resetsAt": stamp})
}

func claudeWindows(body object) []object {
	rows := []object{}
	appendLane := func(kind, model string, n any, reset string) {
		switch kind {
		case "session":
			rows = appendPlanWindow(rows, n, reset, "hour_limit", map[string]string{"count": "5"})
		case "weekly_all":
			rows = appendPlanWindow(rows, n, reset, "weekly_all_models", nil)
		case "weekly_scoped":
			rows = appendPlanWindow(rows, n, reset, "weekly_model", map[string]string{"model": model})
		}
	}
	limits, _ := body["limits"].([]any)
	for _, item := range limits {
		entry, _ := item.(object)
		model, ok := nested(entry, "scope", "model")["display_name"].(string)
		if !ok {
			model = "model"
		}
		appendLane(str(entry, "kind"), model, entry["percent"], str(entry, "resets_at"))
	}
	if len(rows) == 0 {
		for _, lane := range []struct{ field, kind, model string }{
			{"five_hour", "session", ""}, {"seven_day", "weekly_all", ""},
			{"seven_day_opus", "weekly_scoped", "Opus"}, {"seven_day_sonnet", "weekly_scoped", "Sonnet"},
			{"seven_day_oauth_apps", "weekly_scoped", "OAuth apps"}, {"seven_day_routines", "weekly_scoped", "Routines"},
			{"seven_day_claude_routines", "weekly_scoped", "Routines"}, {"claude_routines", "weekly_scoped", "Routines"},
			{"routines", "weekly_scoped", "Routines"}, {"routine", "weekly_scoped", "Routines"},
			{"seven_day_cowork", "weekly_scoped", "Cowork"}, {"cowork", "weekly_scoped", "Cowork"},
		} {
			w := nested(body, lane.field)
			appendLane(lane.kind, lane.model, w["utilization"], str(w, "resets_at"))
		}
	}
	if extra := nested(body, "extra_usage"); extra["is_enabled"] == true {
		n := extra["utilization"]
		if s, ok := n.(string); ok {
			n = json.Number(strings.TrimSpace(s))
		}
		rows = appendPlanWindow(rows, n, str(extra, "resets_at"), "scoped_limit", map[string]string{"period": "Monthly", "name": "Extra usage"})
	}
	return rows
}
