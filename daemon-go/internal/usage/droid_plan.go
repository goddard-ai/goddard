package usage

import (
	"context"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func factoryKey() string {
	home, err := os.UserHomeDir()
	if err != nil {
		return ""
	}
	data, _ := os.ReadFile(filepath.Join(home, ".factory", ".env"))
	for _, line := range strings.Split(string(data), "\n") {
		if value, ok := strings.CutPrefix(strings.TrimSpace(line), "FACTORY_API_KEY="); ok {
			key := strings.Trim(strings.Trim(strings.TrimSpace(value), `"`), "'")
			if key != "" {
				return key
			}
		}
	}
	return ""
}

func FetchDroidPlan(ctx context.Context, key string) (object, error) {
	if key == "" {
		key = factoryKey()
	}
	if key == "" {
		return nil, nil
	}
	return droidPlan(ctx, key, "https://api.factory.ai", "https://app.factory.ai")
}

func droidPlan(ctx context.Context, key, api, app string) (object, error) {
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+key)
	headers.Set("Accept", "application/json")
	headers.Set("Content-Type", "application/json")
	headers.Set("Origin", app)
	headers.Set("Referer", app+"/")
	headers.Set("x-factory-client", "web-app")
	var auth object
	var denied int
	for _, base := range []string{api, app} {
		status, body, err := requestPlan(ctx, base+"/api/app/auth/me", headers, nil)
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if err != nil {
			continue
		}
		if status == 200 {
			auth = body
			break
		}
		if status == 401 || status == 403 {
			denied = status
		}
	}
	if auth == nil {
		if denied != 0 {
			return nil, planError("signin_cannot_read", "provider", "Droid", "status", strconv.Itoa(denied))
		}
		return nil, planError("no_plan_usage", "provider", "Droid")
	}
	subscription := nested(auth, "organization", "subscription")
	tier, ok := subscription["factoryTier"].(string)
	if !ok {
		tier = str(nested(subscription, "orbSubscription", "plan"), "name")
	}
	var label any
	if tier = strings.TrimSpace(tier); tier != "" {
		label = "Factory " + titleCasePlan(tier)
	}
	now := time.Now().Unix()
	if status, body, err := requestPlan(ctx, api+"/api/billing/limits", headers, nil); err == nil && status == 200 && body["usesTokenRateLimitsBilling"] == true {
		if rows := factoryLimits(nested(body, "limits"), now); len(rows) > 0 {
			return object{"planLabel": label, "windows": rows}, nil
		}
	}
	status, body, err := requestPlan(ctx, app+"/api/organization/subscription/usage", headers, nil)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Droid", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
	rows := factoryAllowance(nested(body, "usage"))
	if len(rows) == 0 && label == nil {
		return nil, planError("no_plan_usage", "provider", "Droid")
	}
	return object{"planLabel": label, "windows": rows}, nil
}

func flexibleTimestamp(raw any) (int64, bool) {
	if n, ok := flexibleNumber(raw); ok {
		if n > 1e12 {
			n /= 1000
		}
		return int64(n), true
	}
	text, _ := raw.(string)
	stamp, ok := isoTimestamp(text).(int64)
	return stamp, ok
}

func quotaRow(label string, tr object, scope string, percent float64, reset any) object {
	if scope != "" {
		args := map[string]string{"period": strings.TrimSuffix(label, localization.Translate("usage.limit_suffix")), "name": scope}
		label = localization.Render("usage.scoped_limit", args)
		tr = object{"key": "usage.scoped_limit", "args": args}
	}
	return object{"label": label, "labelI18n": tr, "percent": min(100, max(0, percent)), "resetsAt": reset}
}

func factoryLimits(limits object, now int64) []object {
	rows := []object{}
	for _, pool := range []struct{ key, scope string }{{"standard", ""}, {"core", "Core"}} {
		for _, lane := range []struct {
			key      string
			duration int64
		}{{"fiveHour", 300}, {"weekly", 10080}, {"monthly", 0}} {
			window := nested(limits, pool.key, lane.key)
			used, ok := flexibleNumber(window["usedPercent"])
			if !ok {
				continue
			}
			end, hasEnd := flexibleTimestamp(window["windowEnd"])
			remaining, reported := flexibleNumber(window["secondsRemaining"])
			var reset any
			switch {
			case reported && int64(remaining) > 0:
				reset = now + int64(remaining)
			case hasEnd && end > now:
				reset = end
			case hasEnd && !reported:
				used = 0
			}
			name, tr := WindowLabel(lane.duration, true)
			if lane.duration == 0 {
				name = localization.Translate("usage.monthly_limit")
				tr = object{"key": "usage.monthly_limit"}
			}
			rows = append(rows, quotaRow(name, tr, pool.scope, used, reset))
		}
	}
	return rows
}

func factoryAllowance(usage object) []object {
	var reset any
	if ms, ok := flexibleNumber(usage["endDate"]); ok {
		reset = int64(ms) / 1000
	}
	rows := []object{}
	for _, pool := range []string{"standard", "premium"} {
		lane := nested(usage, pool)
		percent, ok := flexibleNumber(lane["usedRatio"])
		if !ok {
			total, valid := flexibleNumber(lane["totalAllowance"])
			used, found := flexibleNumber(lane["userTokens"])
			if !valid || !found || total <= 0 || total >= 1e12 {
				continue
			}
			percent = used / total * 100
		} else if percent <= 1 {
			percent *= 100
		}
		rows = append(rows, quotaRow("Monthly", nil, titleCasePlan(pool), percent, reset))
	}
	return rows
}
