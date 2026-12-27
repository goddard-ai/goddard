package usage

import (
	"encoding/json"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func codexWindows(windows []object, limits object, scope *string) []object {
	for _, key := range []string{"primary_window", "secondary_window"} {
		w := nested(limits, key)
		n, ok := w["used_percent"].(json.Number)
		if !ok {
			continue
		}
		percent, err := n.Float64()
		if err != nil {
			continue
		}
		duration, _ := w["limit_window_seconds"].(json.Number)
		seconds, err := duration.Int64()
		label, translation := WindowLabel(seconds/60, err == nil)
		if scope != nil {
			args := map[string]string{"period": strings.TrimSuffix(label, localization.Translate("usage.limit_suffix")), "name": *scope}
			label = localization.Render("usage.scoped_limit", args)
			translation = object{"key": "usage.scoped_limit", "args": args}
		}
		var reset any
		if n, ok := w["reset_at"].(json.Number); ok {
			if stamp, err := n.Int64(); err == nil {
				reset = stamp
			}
		}
		windows = append(windows, object{"label": label, "labelI18n": translation, "percent": min(100, max(0, percent)), "resetsAt": reset})
	}
	return windows
}

func parseCodexPlan(body object) object {
	windows := codexWindows(nil, nested(body, "rate_limit"), nil)
	more, _ := body["additional_rate_limits"].([]any)
	for _, raw := range more {
		entry, _ := raw.(object)
		name, ok := entry["limit_name"].(string)
		if !ok {
			name = "Model"
		}
		if !strings.Contains(strings.ToLower(name), "spark") {
			windows = codexWindows(windows, nested(entry, "rate_limit"), &name)
		}
	}
	if len(windows) == 0 {
		return nil
	}
	plan := object{"planLabel": OpenAIPlanLabel(body["plan_type"]), "windows": windows}
	n, _ := nested(body, "rate_limit_reset_credits")["available_count"].(json.Number)
	if available, err := strconv.ParseUint(n.String(), 10, 64); err == nil {
		plan["resetCredits"] = object{"availableCount": min(available, math.MaxUint32), "nextExpiresAt": nil}
	}
	return plan
}

func earliestResetExpiry(body object) *int64 {
	var earliest *int64
	entries, _ := body["credits"].([]any)
	for _, raw := range entries {
		credit, _ := raw.(object)
		if str(credit, "status") != "available" {
			continue
		}
		expires, err := time.Parse(time.RFC3339, str(credit, "expires_at"))
		if err == nil {
			stamp := expires.Unix()
			if earliest == nil || stamp < *earliest {
				earliest = &stamp
			}
		}
	}
	return earliest
}
