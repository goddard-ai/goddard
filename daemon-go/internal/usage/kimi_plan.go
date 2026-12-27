package usage

import (
	"context"
	"encoding/json"
	"math"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

func kimiEndpoint(config string) (string, error) {
	base := strings.TrimSpace(config)
	if base == "" {
		base = "https://api.kimi.com"
	}
	parsed, err := url.Parse(base)
	if err != nil || parsed.Scheme != "https" || parsed.Hostname() == "" || parsed.User != nil {
		return "", planError("base_url_invalid", "provider", "Kimi Code")
	}
	base = strings.TrimRight(parsed.String(), "/")
	if strings.HasSuffix(base, "/coding/v1") {
		return base + "/usages", nil
	}
	if strings.HasSuffix(base, "/coding") {
		return base + "/v1/usages", nil
	}
	return base + "/coding/v1/usages", nil
}

func kimiFileToken(env map[string]string) string {
	for _, key := range []string{"KIMI_CODE_BASE_URL", "KIMI_CODE_OAUTH_HOST", "KIMI_OAUTH_HOST"} {
		if _, exists := env[key]; exists {
			return ""
		}
	}
	dir, ok := env["KIMI_CODE_HOME"]
	if !ok {
		home, err := os.UserHomeDir()
		if err != nil {
			return ""
		}
		dir = filepath.Join(home, ".kimi-code")
	}
	raw, err := os.ReadFile(filepath.Join(dir, "credentials", "kimi-code.json"))
	var body object
	if err != nil || json.Unmarshal(raw, &body) != nil {
		return ""
	}
	expiry, valid := flexibleNumber(body["expires_at"])
	if !valid || int64(expiry) <= time.Now().Unix()+60 {
		return ""
	}
	return strings.TrimSpace(str(body, "access_token"))
}

func FetchKimiPlan(ctx context.Context, env map[string]string) (object, error) {
	headers := http.Header{}
	headers.Set("Accept", "application/json")
	if key := strings.TrimSpace(env["KIMI_CODE_API_KEY"]); key != "" {
		endpoint, err := kimiEndpoint(env["KIMI_CODE_BASE_URL"])
		if err != nil {
			return nil, err
		}
		headers.Set("Authorization", "Bearer "+key)
		body, err := kimiRequest(ctx, endpoint, headers, nil)
		if err != nil {
			return nil, err
		}
		return kimiCodePlan(body), nil
	}
	token := strings.TrimSpace(env["KIMI_AUTH_TOKEN"])
	if token == "" {
		token = strings.TrimSpace(env["kimi_auth_token"])
	}
	hosts := []string{"https://www.kimi.com", "https://www.kimi.ai"}
	if token == "" {
		token = kimiFileToken(env)
		hosts = hosts[:1]
	}
	if token == "" {
		return nil, nil
	}
	var err error
	for _, host := range hosts {
		var plan object
		plan, err = kimiWebPlan(ctx, host, token)
		if err == nil || ctx.Err() != nil {
			return plan, err
		}
	}
	return nil, err
}

func kimiRequest(ctx context.Context, endpoint string, headers http.Header, data []byte) (object, error) {
	status, body, err := requestPlan(ctx, endpoint, headers, data)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
		return body, nil
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Kimi Code", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
}

func kimiWebPlan(ctx context.Context, host, token string) (object, error) {
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+token)
	headers.Set("Cookie", "kimi-auth="+token)
	headers.Set("Accept", "application/json")
	headers.Set("connect-protocol-version", "1")
	headers.Set("x-msh-platform", "web")
	headers.Set("Origin", host)
	headers.Set("Referer", host+"/code/console")
	headers.Set("Accept-Language", "en-US,en")
	body, err := kimiRequest(ctx, host+"/apiv2/kimi.gateway.billing.v1.BillingService/GetUsages", headers, []byte(`{"scope":["FEATURE_CODING"]}`))
	if err != nil {
		return nil, err
	}
	rows := []object{}
	entries, _ := body["usages"].([]any)
	for _, raw := range entries {
		entry, _ := raw.(object)
		if str(entry, "scope") != "FEATURE_CODING" {
			continue
		}
		rows = kimiDetail(rows, nested(entry, "detail"), 10080)
		rows = kimiSession(rows, entry)
	}
	var label any
	if profile, err := kimiRequest(ctx, host+"/apiv2/kimi.gateway.membership.v2.MembershipService/GetSubscription", headers, []byte("{}")); err == nil {
		sub := nested(profile, "subscription")
		if sub["active"] == true && str(sub, "status") == "SUBSCRIPTION_STATUS_ACTIVE" {
			if title := strings.TrimSpace(str(nested(sub, "goods"), "title")); title != "" {
				label = title
			}
		}
	}
	if len(rows) == 0 && label == nil {
		return nil, planError("no_plan_usage", "provider", "Kimi Code")
	}
	return object{"planLabel": label, "windows": rows}, nil
}

func kimiCodePlan(body object) object {
	rows := kimiDetail([]object{}, nested(body, "usage"), 10080)
	for _, lane := range []struct {
		key     string
		minutes int64
	}{{"limit_5h", 300}, {"limit_7d", 10080}, {"limit_month_total", 0}} {
		pool := nested(body, "usages", lane.key)
		ratio, ok := flexibleNumber(pool["used_ratio"])
		if !ok || ratio < 0 {
			continue
		}
		percent := min(1, ratio) * 100
		if lane.minutes == 0 {
			rows = append(rows, monthlyQuota("", percent, kimiReset(pool)))
		} else {
			label, tr := WindowLabel(lane.minutes, true)
			rows = append(rows, quotaRow(label, tr, "", percent, kimiReset(pool)))
		}
	}
	rows = kimiSession(rows, body)
	var label any
	level := strings.TrimSpace(str(nested(body, "user", "membership"), "level"))
	if level != "" && level != "LEVEL_UNSPECIFIED" {
		label = level
		if version, present := body["version"]; !present || version == "GOODS_VERSION_V1" {
			names := map[string]string{"LEVEL_FREE": "Adagio", "LEVEL_TRIAL": "Andante", "LEVEL_BASIC": "Moderato", "LEVEL_INTERMEDIATE": "Allegretto", "LEVEL_ADVANCED": "Allegro"}
			if name := names[level]; name != "" {
				label = name
			}
		}
	}
	if len(rows) == 0 && label == nil {
		return nil
	}
	return object{"planLabel": label, "windows": rows}
}

func kimiReset(detail object) any {
	for _, key := range []string{"resetTime", "resetAt", "reset_time", "reset_at"} {
		if stamp, ok := flexibleTimestamp(detail[key]); ok {
			return stamp
		}
	}
	return nil
}

func kimiSession(rows []object, entry object) []object {
	limits, _ := entry["limits"].([]any)
	if len(limits) == 0 {
		return rows
	}
	lane, _ := limits[0].(object)
	window := nested(lane, "window")
	unit := map[string]int64{"TIME_UNIT_MINUTE": 1, "TIME_UNIT_HOUR": 60, "TIME_UNIT_DAY": 1440}[str(window, "timeUnit")]
	var mins int64
	if n, ok := flexibleNumber(window["duration"]); ok && unit > 0 && n > 0 && n < float64(math.MaxInt64/unit) {
		mins = int64(n) * unit
	}
	return kimiDetail(rows, nested(lane, "detail"), mins)
}

func kimiDetail(rows []object, detail object, minutes int64) []object {
	limit, ok := flexibleNumber(detail["limit"])
	if !ok || limit <= 0 {
		return rows
	}
	var percent float64
	if used, ok := flexibleNumber(detail["used"]); ok {
		percent = used / limit * 100
	} else if left, ok := flexibleNumber(detail["remaining"]); ok {
		percent = 100 - left/limit*100
	} else {
		return rows
	}
	label, tr := WindowLabel(minutes, minutes > 0)
	return append(rows, quotaRow(label, tr, "", percent, kimiReset(detail)))
}
