package usage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"

	_ "github.com/mattn/go-sqlite3"
)

func openCodeStoreKey(ctx context.Context, path string) (string, bool) {
	absolute, err := filepath.Abs(path)
	if err != nil {
		return "", false
	}
	uri := url.URL{Scheme: "file", Path: filepath.ToSlash(absolute), RawQuery: "mode=ro&_busy_timeout=500"}
	db, err := sql.Open("sqlite3", uri.String())
	if err != nil {
		return "", false
	}
	defer db.Close()
	rows, err := db.QueryContext(ctx, `SELECT value FROM credential WHERE integration_id='opencode-go' ORDER BY active DESC,time_updated DESC`)
	if err != nil {
		return "", false
	}
	defer rows.Close()
	for rows.Next() {
		var raw string
		var credential object
		if rows.Scan(&raw) != nil || json.Unmarshal([]byte(raw), &credential) != nil || str(credential, "type") != "key" {
			continue
		}
		if key := strings.TrimSpace(str(credential, "key")); key != "" {
			return key, true
		}
	}
	// A store without a Go entry supersedes any legacy auth.json entry.
	return "", true
}

func openCodeStoredCredential(ctx context.Context) string {
	raw := []byte(os.Getenv("OPENCODE_AUTH_CONTENT"))
	if !json.Valid(raw) {
		dir := os.Getenv("XDG_DATA_HOME")
		if dir == "" {
			home, err := os.UserHomeDir()
			if err != nil {
				return ""
			}
			dir = filepath.Join(home, ".local", "share")
		}
		data := filepath.Join(dir, "opencode")
		db := os.Getenv("OPENCODE_DB")
		if db == "" {
			db = "opencode.db"
		}
		if !filepath.IsAbs(db) {
			db = filepath.Join(data, db)
		}
		if key, found := openCodeStoreKey(ctx, db); found {
			return key
		}
		raw, _ = os.ReadFile(filepath.Join(data, "auth.json"))
	}
	var auth object
	if json.Unmarshal(raw, &auth) != nil {
		return ""
	}
	entry := nested(auth, "opencode-go")
	if str(entry, "type") != "api" {
		return ""
	}
	return strings.TrimSpace(str(entry, "key"))
}

func FetchOpenCodePlan(ctx context.Context) (object, error) {
	key := openCodeStoredCredential(ctx)
	if key == "" {
		key = strings.TrimSpace(os.Getenv("OPENCODE_API_KEY"))
	}
	if key == "" {
		return nil, nil
	}
	return openCodePlan(ctx, key, "https://opencode.ai/zen/go/v1/usage")
}

func openCodePlan(ctx context.Context, key, endpoint string) (object, error) {
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+key)
	headers.Set("User-Agent", "waku")
	headers.Set("Accept", "application/json")
	status, body, err := requestPlan(ctx, endpoint, headers, nil)
	if err != nil {
		return nil, err
	}
	switch status {
	case 200:
	case 401:
		return nil, planError("opencode_go_key_rejected", "status", "401")
	case 403:
		if detail := planErrorDetail(body); detail != "" {
			return nil, errors.New(detail)
		}
		return nil, planError("opencode_go_not_entitled")
	case 429:
		return nil, planError("rate_limited")
	default:
		return nil, planHTTPError(status, body)
	}
	var windows []object
	for _, row := range []struct {
		field, key string
		args       map[string]string
	}{
		{"rolling", "hour_limit", map[string]string{"count": "5"}},
		{"weekly", "weekly_limit", nil},
		{"monthly", "monthly_limit", nil},
	} {
		w := nested(body, "usage", row.field)
		windows = appendPlanWindow(windows, w["percent"], str(w, "resetsAt"), row.key, row.args)
	}
	if len(windows) == 0 {
		return nil, planError("no_rate_limit_windows")
	}
	return object{"planLabel": "Go", "windows": windows}, nil
}
