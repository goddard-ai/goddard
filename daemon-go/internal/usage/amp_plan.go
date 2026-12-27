package usage

import (
	"context"
	"math"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func FetchAmpPlan(ctx context.Context, key string) (object, error) {
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+key)
	status, body, err := requestPlan(ctx, "https://ampcode.com/api/internal?userDisplayBalanceInfo", headers, []byte(`{"method":"userDisplayBalanceInfo","params":{}}`))
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Amp", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
	if body["ok"] == false {
		failure := nested(body, "error")
		if str(failure, "code") == "auth-required" {
			return nil, planError("signin_required", "provider", "Amp")
		}
		message, ok := failure["message"].(string)
		if !ok {
			message = "API error"
		}
		return nil, planError("probe_failed", "provider", "Amp", "error", message)
	}
	return AmpPlan(str(nested(body, "result"), "displayText"), time.Now())
}

var ampNumbers = regexp.MustCompile(`[0-9][0-9,.]*`)
var ampEscapes = regexp.MustCompile(`\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))`)

func ampAmounts(text string) []float64 {
	var out []float64
	for _, part := range ampNumbers.FindAllString(text, -1) {
		if n, err := strconv.ParseFloat(strings.ReplaceAll(part, ",", ""), 64); err == nil {
			out = append(out, n)
		}
	}
	return out
}

func ampDaily(now time.Time) any {
	zone, err := time.LoadLocation("America/New_York")
	if err != nil {
		return nil
	}
	y, m, d := now.In(zone).Date()
	reset := time.Date(y, m, d, 20, 0, 0, 0, zone)
	if !reset.After(now) {
		reset = reset.AddDate(0, 0, 1)
	}
	return reset.Unix()
}

func ampRenewal(line string, now time.Time) any {
	_, tail, ok := strings.Cut(line, "renewal in")
	if !ok {
		return nil
	}
	count := -1
	unit := ""
	for _, word := range strings.Fields(tail) {
		if n, err := strconv.ParseUint(strings.ReplaceAll(word, ",", ""), 10, 32); count < 0 && err == nil {
			count = int(n)
		}
		if unit == "" && (strings.HasPrefix(word, "day") || strings.HasPrefix(word, "month")) {
			unit = word
		}
	}
	if count < 0 || unit == "" {
		return nil
	}
	if strings.HasPrefix(unit, "day") {
		return now.Unix() + int64(count)*86400
	}
	return billingMonthEnd(now, count)
}

func billingMonthEnd(now time.Time, count int) any {
	// Clamp the billing anchor to the last day of a shorter month.
	now = now.UTC()
	first := now.AddDate(0, 0, 1-now.Day()).AddDate(0, count, 0)
	if first.Year() > 262142 {
		return nil
	}
	last := first.AddDate(0, 1, -1).Day()
	return first.AddDate(0, 0, min(now.Day(), last)-1).Unix()
}

func AmpPlan(text string, now time.Time) (object, error) {
	text = strings.ReplaceAll(ampEscapes.ReplaceAllString(text, ""), "**", "")
	var label any
	var rows []object
	push := func(key string, percent float64, reset any) {
		tr := object{"key": key}
		var args map[string]string
		if key == "usage.scoped_limit" {
			args = map[string]string{"period": "Monthly", "name": "Orb"}
			tr["args"] = args
		}
		rows = append(rows, object{"label": localization.Render(key, args), "labelI18n": tr, "percent": min(100, max(0, percent)), "resetsAt": reset})
	}
	for _, line := range strings.Split(text, "\n") {
		line = strings.TrimSpace(line)
		if rest, ok := strings.CutPrefix(line, "Amp Free:"); ok {
			a := ampAmounts(rest)
			if strings.Contains(rest, "% remaining") {
				var reset any
				if strings.Contains(rest, "resets daily") {
					reset = ampDaily(now)
				}
				if len(a) > 0 {
					push("usage.daily_limit", 100-a[0], reset)
				}
			} else if len(a) >= 2 && a[1] > 0 && strings.Contains(rest, "remaining") {
				var mins int64
				var reset any
				if _, tail, ok := strings.Cut(rest, "replenishes"); ok {
					if rates := ampAmounts(tail); len(rates) > 0 && rates[0] > 0 {
						mins = int64(math.Round(a[1] / rates[0] * 60))
						reset = now.Unix() + int64(math.Round((a[1]-a[0])/rates[0]*3600))
					}
				}
				name, tr := WindowLabel(mins, reset != nil)
				rows = append(rows, object{"label": name, "labelI18n": tr, "percent": min(100, max(0, (a[1]-a[0])/a[1]*100)), "resetsAt": reset})
			}
			continue
		}
		var name string
		if rest, ok := strings.CutPrefix(line, "Subscription "); ok && strings.Contains(rest, ":") {
			name, _, _ = strings.Cut(rest, ":")
		} else if rest, ok := strings.CutPrefix(line, "Amp "); ok && strings.Contains(rest, " Subscription:") {
			name, _, _ = strings.Cut(rest, " Subscription:")
		}
		if name = strings.TrimSpace(name); name != "" {
			if label == nil {
				label = name
			}
			if strings.Contains(line, "other usage") {
				a := ampAmounts(line)
				reset := ampRenewal(line, now)
				if len(a) > 0 {
					push("usage.monthly_limit", 100-a[0], reset)
				}
				if len(a) > 1 && strings.Contains(line, "orb usage") {
					push("usage.scoped_limit", 100-a[1], reset)
				}
			}
		} else if strings.Contains(line, " Tier: agent usage") {
			if rest, ok := strings.CutPrefix(line, "Amp "); ok && label == nil {
				name, _, _ = strings.Cut(rest, " Tier:")
				if name = strings.TrimSpace(name); name != "" {
					label = name
				}
			}
			if a := ampAmounts(line); len(a) >= 2 && a[1] > 0 {
				push("usage.monthly_limit", (a[1]-a[0])/a[1]*100, ampRenewal(line, now))
			}
		}
	}
	if len(rows) == 0 {
		return nil, planError("no_plan_usage", "provider", "Amp")
	}
	return object{"planLabel": label, "windows": rows}, nil
}
