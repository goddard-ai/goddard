package usage

import (
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
)

func cursorStateDB() string {
	var roots []string
	home, err := os.UserHomeDir()
	if err == nil {
		roots = append(roots, filepath.Join(home, "Library", "Application Support"))
	}
	if root, ok := os.LookupEnv("XDG_CONFIG_HOME"); ok {
		roots = append(roots, root)
	} else if err == nil {
		roots = append(roots, filepath.Join(home, ".config"))
	}
	if runtime.GOOS == "windows" {
		if dir, err := os.UserConfigDir(); err == nil {
			roots = append(roots, dir)
		}
	}
	for _, dir := range roots {
		path := filepath.Join(dir, "Cursor", "User", "globalStorage", "state.vscdb")
		if _, err := os.Stat(path); err == nil {
			return path
		}
	}
	return ""
}

func cursorAccount(ctx context.Context, path string) (string, string, error) {
	if path == "" {
		return "", "", nil
	}
	uri := url.URL{Scheme: "file", Path: filepath.ToSlash(path), RawQuery: "mode=ro&_busy_timeout=250"}
	db, err := sql.Open("sqlite3", uri.String())
	if err != nil {
		return "", "", planError("read_file", "path", path)
	}
	defer db.Close()
	if err = db.PingContext(ctx); err != nil {
		return "", "", planError("read_file", "path", path)
	}
	var raw []byte
	if db.QueryRowContext(ctx, "SELECT value FROM ItemTable WHERE key='cursorAuth/accessToken'").Scan(&raw) != nil {
		return "", "", nil
	}
	token := strings.TrimSpace(string(raw))
	if !strings.HasPrefix(token, "ey") && len(raw)%2 == 0 {
		units := make([]uint16, len(raw)/2)
		for i := range units {
			units[i] = binary.LittleEndian.Uint16(raw[i*2:])
		}
		decoded := strings.TrimSpace(strings.TrimPrefix(string(utf16.Decode(units)), "\ufeff"))
		if strings.HasPrefix(decoded, "ey") {
			token = decoded
		}
	}
	parts := strings.Split(token, ".")
	if len(parts) < 2 {
		return "", "", nil
	}
	data, err := base64.RawURLEncoding.DecodeString(parts[1])
	var claims object
	decoder := json.NewDecoder(strings.NewReader(string(data)))
	decoder.UseNumber()
	if err != nil || !json.Valid(data) || decoder.Decode(&claims) != nil {
		return "", "", nil
	}
	if exp, ok := flexibleNumber(claims["exp"]); ok && int64(exp) <= time.Now().Unix()+60 {
		return "", "", planError("session_expired", "provider", "Cursor")
	}
	sub := str(claims, "sub")
	id := sub[strings.LastIndex(sub, "|")+1:]
	if id == "" || strings.ContainsAny(id+token, ";\r\n") {
		return "", "", nil
	}
	return id, token, nil
}

func FetchCursorPlan(ctx context.Context) (object, error) {
	id, token, err := cursorAccount(ctx, cursorStateDB())
	if err != nil || id == "" {
		return nil, err
	}
	return cursorPlan(ctx, id, token, "https://cursor.com/api")
}

func cursorPlan(ctx context.Context, id, token, base string) (object, error) {
	headers := http.Header{}
	headers.Set("Cookie", "WorkosCursorSessionToken="+id+"%3A%3A"+token)
	headers.Set("Accept", "application/json")
	status, body, err := requestPlan(ctx, base+"/usage-summary", headers, nil)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
	case 401, 403:
		return nil, planError("signin_cannot_read", "provider", "Cursor", "status", strconv.Itoa(status))
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
	var label any
	if tier, ok := body["membershipType"].(string); ok {
		tier = strings.TrimSpace(tier)
		switch tier {
		case "pro_plus":
			tier = "Pro+"
		case "business":
			tier = "Team"
		case "hobby", "free_trial":
			tier = "Free"
		default:
			tier = titleCasePlan(tier)
		}
		label = "Cursor " + tier
	}
	rows := cursorSummary(body)
	if len(rows) == 0 {
		status, legacy, err := requestPlan(ctx, base+"/usage?user="+url.QueryEscape(id), headers, nil)
		if err != nil {
			var problem *PlanError
			if !errors.As(err, &problem) || problem.Key != "usage_error.invalid_json" {
				return nil, err
			}
		}
		if status == 200 {
			rows = cursorLegacy(legacy)
		}
	}
	if len(rows) == 0 && label == nil {
		return nil, planError("no_plan_usage", "provider", "Cursor")
	}
	return object{"planLabel": label, "windows": rows}, nil
}

func monthlyQuota(scope string, percent float64, reset any) object {
	return quotaRow(localization.Translate("usage.monthly_limit"), object{"key": "usage.monthly_limit"}, scope, percent, reset)
}

func cursorSummary(body object) []object {
	reset := isoTimestamp(str(body, "billingCycleEnd"))
	rows := []object{}
	add := func(lane object, scope string) {
		used, ok := flexibleNumber(lane["used"])
		limit, valid := flexibleNumber(lane["limit"])
		if ok && valid && limit > 0 {
			rows = append(rows, monthlyQuota(scope, used/limit*100, reset))
		}
	}
	plan := nested(body, "individualUsage", "plan")
	if percent, ok := flexibleNumber(plan["totalPercentUsed"]); ok {
		rows = append(rows, monthlyQuota("", percent, reset))
	} else {
		add(plan, "")
	}
	if lane := nested(body, "individualUsage", "onDemand"); lane["enabled"] == true {
		add(lane, "On-demand")
	}
	if len(rows) == 0 {
		add(nested(body, "teamUsage", "pooled"), "Team")
	}
	return rows
}

func cursorLegacy(body object) []object {
	var reset any
	if stamp, ok := isoTimestamp(str(body, "startOfMonth")).(int64); ok {
		reset = billingMonthEnd(time.Unix(stamp, 0), 1)
	}
	best, found := 0.0, false
	for key, item := range body {
		lane, _ := item.(object)
		used, ok := flexibleNumber(lane["numRequestsTotal"])
		if !ok {
			used, ok = flexibleNumber(lane["numRequests"])
		}
		limit, valid := flexibleNumber(lane["maxRequestUsage"])
		if !ok || !valid || limit <= 0 {
			continue
		}
		percent := used / limit * 100
		if key == "gpt-4" {
			best, found = percent, true
			break
		}
		if !found || percent > best {
			best, found = percent, true
		}
	}
	if !found {
		return []object{}
	}
	return []object{monthlyQuota("", best, reset)}
}
