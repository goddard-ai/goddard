package usage

import (
	"context"
	"maps"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func FetchCopilotPlan(ctx context.Context, host, token string) (object, error) {
	if token == "" {
		return nil, nil
	}
	headers := http.Header{}
	headers.Set("Authorization", "token "+token)
	headers.Set("Accept", "application/json")
	headers.Set("Editor-Version", "vscode/1.96.2")
	headers.Set("Editor-Plugin-Version", "copilot-chat/0.26.7")
	headers.Set("User-Agent", "GitHubCopilotChat/0.26.7")
	headers.Set("X-Github-Api-Version", "2025-04-01")
	status, body, err := requestPlan(ctx, "https://"+host+"/copilot_internal/user", headers, nil)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
		return copilotPlan(body)
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "GitHub Copilot", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
}

func isoTimestamp(text string) any {
	for _, layout := range []string{time.RFC3339, "2006-01-02T15:04:05", time.DateOnly} {
		if stamp, err := time.Parse(layout, strings.TrimSpace(text)); err == nil {
			return stamp.Unix()
		}
	}
	return nil
}

func titleCasePlan(raw string) string {
	words := strings.FieldsFunc(raw, func(r rune) bool { return r == '_' || r == '-' || r == ' ' })
	for i, word := range words {
		_, size := utf8.DecodeRuneInString(word)
		words[i] = strings.ToUpper(word[:size]) + word[size:]
	}
	return strings.Join(words, " ")
}

func copilotPercent(snapshot object) (float64, bool) {
	if snapshot["unlimited"] == true {
		return 0, false
	}
	limit, ok := flexibleNumber(snapshot["entitlement"])
	left, valid := flexibleNumber(snapshot["remaining"])
	if ok && valid && limit == 0 && left == 0 {
		return 0, false
	}
	if percent, found := flexibleNumber(snapshot["percent_remaining"]); found {
		return 100 - percent, true
	}
	if ok && valid && limit > 0 {
		return 100 - left/limit*100, true
	}
	return 0, false
}

func copilotPlan(body object) (object, error) {
	reset := isoTimestamp(str(body, "quota_reset_date"))
	rows := []object{}
	push := func(name string, percent float64) {
		period := strings.TrimSuffix(localization.Translate("usage.monthly_limit"), localization.Translate("usage.limit_suffix"))
		args := map[string]string{"period": period, "name": name}
		rows = append(rows, object{"label": localization.Render("usage.scoped_limit", args), "labelI18n": object{"key": "usage.scoped_limit", "args": args}, "percent": min(100, max(0, percent)), "resetsAt": reset})
	}
	snapshots := nested(body, "quota_snapshots")
	keys := slices.Sorted(maps.Keys(snapshots))
	lookup := func(name string, needles ...string) {
		for _, needle := range needles {
			for _, key := range keys {
				if strings.Contains(strings.ToLower(key), needle) {
					if percent, ok := copilotPercent(nested(snapshots, key)); ok {
						if name == "" {
							name = key
						}
						push(name, percent)
						return
					}
				}
			}
		}
	}
	lookup("Premium requests", "premium", "completion", "code")
	lookup("Chat", "chat")
	if len(rows) == 0 {
		lookup("", "")
	}
	if len(rows) == 0 {
		for _, row := range []struct{ key, label string }{{"completions", "Premium requests"}, {"chat", "Chat"}} {
			limit, ok := flexibleNumber(nested(body, "monthly_quotas")[row.key])
			left, valid := flexibleNumber(nested(body, "limited_user_quotas")[row.key])
			if ok && valid && limit > 0 {
				push(row.label, 100-left/limit*100)
			}
		}
	}
	var label any
	if name := titleCasePlan(str(body, "copilot_plan")); name != "" && name != "Unknown" {
		label = name
	}
	if len(rows) == 0 && label == nil {
		return nil, planError("no_rate_limit_windows")
	}
	return object{"planLabel": label, "windows": rows}, nil
}
