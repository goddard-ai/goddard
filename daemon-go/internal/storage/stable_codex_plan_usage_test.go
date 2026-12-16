package storage

import (
	"encoding/json"
	"testing"
)

func TestCodexPlanUsageProjection(t *testing.T) {
	usage := codexPlanUsage(json.RawMessage(`{"rateLimits":{"planType":"pro","primary":{"usedPercent":120,"windowDurationMins":300,"resetsAt":42},"secondary":{"usedPercent":-2,"windowDurationMins":10080,"resetsAt":-1}}}`))
	if usage["planLabel"] != "Pro (20x)" {
		t.Fatalf("plan: %+v", usage)
	}
	windows := usage["windows"].([]map[string]any)
	if len(windows) != 2 || windows[0]["label"] != "5-hour limit" || windows[0]["percent"] != float64(100) || windows[0]["resetsAt"] != int64(42) || windows[1]["label"] != "Weekly limit" || windows[1]["percent"] != float64(0) || windows[1]["resetsAt"] != int64(-1) {
		t.Fatalf("windows: %+v", windows)
	}
	translation := windows[0]["labelI18n"].(map[string]any)
	if translation["key"] != "usage.hour_limit" || translation["args"].(map[string]string)["count"] != "5" {
		t.Fatalf("translation: %+v", translation)
	}
	if _, exists := usage["resetCredits"]; exists {
		t.Fatal("rolling snapshot unexpectedly replaced reset credits")
	}
	for _, tc := range []struct {
		duration int64
		valid    bool
		want     string
	}{{0, false, "Usage limit"}, {1, true, "1-hour limit"}, {61, true, "2-hour limit"}, {1440, true, "1-day limit"}, {1441, true, "2-day limit"}, {10080, true, "Weekly limit"}} {
		if label, _ := codexUsageWindowLabel(tc.duration, tc.valid); label != tc.want {
			t.Fatalf("duration %d: %s", tc.duration, label)
		}
	}
	if usage := codexPlanUsage(json.RawMessage(`{"rateLimits":{"primary":{"usedPercent":"bad"}}}`)); usage != nil {
		t.Fatalf("invalid window emitted: %+v", usage)
	}
}
