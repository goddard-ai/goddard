package usage

import (
	"context"
	"encoding/json"
	"math"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

func flexibleNumber(raw any) (float64, bool) {
	var text string
	switch v := raw.(type) {
	case float64:
		return v, !math.IsNaN(v) && !math.IsInf(v, 0)
	case json.Number:
		text = v.String()
	case string:
		text = strings.TrimSpace(v)
	default:
		return 0, false
	}
	n, err := strconv.ParseFloat(text, 64)
	return n, err == nil && !math.IsNaN(n) && !math.IsInf(n, 0)
}

func FetchMusePlan(ctx context.Context) (object, error) {
	path, ok := os.LookupEnv("MUSE_AUTH_PATH")
	if !ok {
		home, err := os.UserHomeDir()
		if err != nil {
			return nil, nil
		}
		path = filepath.Join(home, ".config", "muse", "auth.json")
	}
	raw, err := os.ReadFile(path)
	var auth object
	if err != nil || json.Unmarshal(raw, &auth) != nil {
		return nil, nil
	}
	token := strings.TrimSpace(str(nested(auth, "providers", "meta"), "access_token"))
	if !strings.HasPrefix(token, "dca:") {
		return nil, nil
	}
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+token)
	headers.Set("x-api-version", "1.0.0")
	status, body, err := requestPlan(ctx, "https://api.meta.ai/muse-code/key", headers, []byte("{}"))
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
		return musePlan(body)
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Muse Code", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
}

func musePlan(body object) (object, error) {
	if body["require_payment"] == true || body["is_subs_active"] != true {
		return nil, planError("no_active_subscription", "provider", "Muse Code")
	}
	var tier any
	if label := strings.TrimSpace(str(body, "subs_tier_name")); label != "" {
		tier = label
	}
	rows := []object{}
	for _, name := range []string{"window", "weekly"} {
		lane := nested(body, "subs_usage", name)
		n, ok := flexibleNumber(lane["used_percent"])
		if !ok {
			continue
		}
		mins, valid := flexibleNumber(lane["window_duration_mins"])
		if name == "weekly" {
			mins, valid = 7*24*60, true
		}
		label, translation := WindowLabel(int64(mins), valid)
		var stamp any
		if value, ok := flexibleNumber(lane["resets_at"]); ok && value >= 1 && value < 64092211200 {
			stamp = int64(value)
		}
		rows = append(rows, object{"label": label, "labelI18n": translation, "percent": n, "resetsAt": stamp})
	}
	if len(rows) == 0 && tier == nil {
		return nil, planError("no_rate_limit_windows")
	}
	return object{"planLabel": tier, "windows": rows}, nil
}
