package usage

import (
	"database/sql"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestClaudePlanWindowsAndProfile(t *testing.T) {
	auth, err := parseClaudeCredentials([]byte(`{"claudeAiOauth":{"accessToken":" synthetic ","rateLimitTier":"default_claude_max_5x"}}`))
	if err != nil {
		t.Fatal(err)
	}
	for _, profile := range []bool{true, false} {
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Header.Get("Authorization") != "Bearer synthetic" || r.UserAgent() != "claude-code/2.1.0" {
				t.Error("wrong account headers")
			}
			switch r.URL.Path {
			case "/usage":
				if r.Header.Get("Anthropic-Beta") != "oauth-2025-04-20" {
					t.Error("missing usage beta header")
				}
				fmt.Fprint(w, `{"limits":[{"kind":"session","percent":-1},{"kind":"weekly_all","percent":90},{"kind":"weekly_scoped","percent":101,"scope":{"model":{"display_name":"Sonnet"}}}],"five_hour":{"utilization":50},"extra_usage":{"is_enabled":true,"utilization":" 32.5 ","resets_at":"1970-01-01T00:00:35Z"}}`)
			case "/profile":
				if r.Header.Get("Anthropic-Beta") != "" {
					t.Error("unexpected profile beta header")
				}
				if profile {
					fmt.Fprint(w, `{"organization":{"organization_type":"claude_max","rate_limit_tier":"default_claude_max_20x"}}`)
				} else {
					w.WriteHeader(500)
				}
			default:
				w.WriteHeader(404)
			}
		}))
		plan, err := claudePlan(t.Context(), auth, nil, server.URL)
		server.Close()
		if err != nil {
			t.Fatal(err)
		}
		expected := "Max (5x)"
		if profile {
			expected = "Max (20x)"
		}
		rows := plan["windows"].([]object)
		if plan["planLabel"] != expected || len(rows) != 4 || rows[0]["percent"] != float64(0) || rows[2]["percent"] != float64(100) || rows[3]["percent"] != 32.5 || rows[3]["resetsAt"] != int64(35) {
			t.Fatal(plan)
		}
	}
	rows := claudeWindows(object{"seven_day_opus": object{"utilization": json.Number("55")}, "five_hour": object{"utilization": json.Number("1")}})
	if len(rows) != 2 || rows[0]["label"] != "5-hour limit" || rows[1]["labelI18n"].(object)["args"].(map[string]string)["model"] != "Opus" {
		t.Fatal(rows)
	}
}

func TestOpenCodeCredentialPrecedence(t *testing.T) {
	root := t.TempDir()
	t.Setenv("XDG_DATA_HOME", root)
	t.Setenv("OPENCODE_AUTH_CONTENT", "")
	t.Setenv("OPENCODE_API_KEY", "")
	t.Setenv("OPENCODE_DB", "alternate.sqlite")
	dir := filepath.Join(root, "opencode")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "auth.json"), []byte(`{"opencode-go":{"type":"api","key":"legacy"}}`), 0600); err != nil {
		t.Fatal(err)
	}
	dbPath := filepath.Join(dir, "alternate.sqlite")
	if openCodeStoredCredential(t.Context()) != "legacy" {
		t.Fatal("missing legacy credential")
	}
	if _, err := os.Stat(dbPath); !os.IsNotExist(err) {
		t.Fatal("probe created store")
	}
	db, err := sql.Open("sqlite3", dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err = db.Exec(`CREATE TABLE credential(integration_id TEXT,value TEXT,active INTEGER,time_updated INTEGER);
 INSERT INTO credential VALUES ('opencode','{"type":"key","key":"ignored"}',1,1)`); err != nil {
		t.Fatal(err)
	}
	if plan, err := FetchOpenCodePlan(t.Context()); err != nil || plan != nil {
		t.Fatal("empty store did not supersede legacy credential")
	}
	if _, err = db.Exec(`INSERT INTO credential VALUES ('opencode-go','{"type":"key","key":"inactive"}',0,2),('opencode-go','{"type":"key","key":"active"}',1,1)`); err != nil {
		t.Fatal(err)
	}
	if openCodeStoredCredential(t.Context()) != "active" {
		t.Fatal("active key not selected")
	}
	t.Setenv("OPENCODE_AUTH_CONTENT", `{"opencode-go":{"type":"api","key":" override "}}`)
	if openCodeStoredCredential(t.Context()) != "override" {
		t.Fatal("override ignored")
	}
}

func TestOpenCodePlanUsage(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer fixture" {
			t.Error("wrong token")
		}
		if r.URL.Path == "/blocked" {
			w.WriteHeader(403)
			fmt.Fprint(w, `{"error":{"message":"Subscription required"}}`)
			return
		}
		fmt.Fprint(w, `{"usage":{"rolling":{"percent":1},"weekly":{"percent":52.5,"resetsAt":"1970-01-01T01:00:42+01:00"},"monthly":{"percent":110}}}`)
	}))
	defer server.Close()
	plan, err := openCodePlan(t.Context(), "fixture", server.URL)
	if err != nil {
		t.Fatal(err)
	}
	rows := plan["windows"].([]object)
	if plan["planLabel"] != "Go" || len(rows) != 3 || rows[1]["resetsAt"] != int64(42) || rows[2]["percent"] != float64(100) {
		t.Fatal(plan)
	}
	if _, err = openCodePlan(t.Context(), "fixture", server.URL+"/blocked"); err == nil || err.Error() != "Subscription required" {
		t.Fatal(err)
	}
}

func TestMuseAndGrokQuotaVariants(t *testing.T) {
	plan, err := musePlan(object{"is_subs_active": true, "subs_tier_name": " Pro "})
	if err != nil || plan["planLabel"] != "Pro" || len(plan["windows"].([]object)) != 0 {
		t.Fatal(plan, err)
	}
	plan, err = musePlan(object{"is_subs_active": true, "subs_usage": object{
		"window": object{"used_percent": "42.5", "window_duration_mins": "300", "resets_at": "90000000000"},
		"weekly": object{"used_percent": json.Number("97"), "resets_at": "42"},
	}})
	if err != nil {
		t.Fatal(err)
	}
	windows := plan["windows"].([]object)
	if len(windows) != 2 || windows[0]["resetsAt"] != nil || windows[0]["percent"] != 42.5 || windows[0]["label"] != "5-hour limit" || windows[1]["resetsAt"] != int64(42) {
		t.Fatal(plan)
	}
	if _, err = musePlan(object{"require_payment": true, "is_subs_active": true}); err == nil {
		t.Fatal("accepted inactive plan")
	}
	plan, err = GrokBilling(object{"subscription_tier": "Team"})
	if err != nil || plan["planLabel"] != "Team" || len(plan["windows"].([]object)) != 0 {
		t.Fatal(plan, err)
	}
	plan, err = GrokBilling(object{"config": object{"creditUsagePercent": 105.0}})
	if err != nil || plan["windows"].([]object)[0]["percent"] != 100.0 {
		t.Fatal(plan, err)
	}
}

func TestCopilotPlanQuotas(t *testing.T) {
	plan, err := copilotPlan(object{"copilot_plan": "individual_pro", "quota_reset_date": "1970-01-02", "quota_snapshots": object{
		"premium":     object{"unlimited": true, "percent_remaining": "20"},
		"completions": object{"remaining": "15", "entitlement": "60"},
		"chat":        object{"percent_remaining": "55"},
	}})
	if err != nil {
		t.Fatal(err)
	}
	rows := plan["windows"].([]object)
	if plan["planLabel"] != "Individual Pro" || len(rows) != 2 || rows[0]["percent"] != 75.0 || rows[1]["percent"] != 45.0 || rows[0]["resetsAt"] != int64(86400) {
		t.Fatal(plan)
	}
	plan, err = copilotPlan(object{"quota_snapshots": object{"chat": object{"remaining": "0", "entitlement": "0", "percent_remaining": "1"}}, "monthly_quotas": object{"chat": "10"}, "limited_user_quotas": object{"chat": "3"}})
	if err != nil || plan["windows"].([]object)[0]["percent"] != 70.0 {
		t.Fatal(plan, err)
	}
}

func TestAmpPlanBalancesAndResetDates(t *testing.T) {
	now := time.Date(2028, 1, 31, 12, 0, 0, 0, time.UTC)
	plan, err := AmpPlan("**Amp Free:** $7.00 / $10.00 remaining (replenishes +$0.48 / hour)\nSubscription Pro: 75% other usage and 83% orb usage remaining renewal in 1 month", now)
	if err != nil {
		t.Fatal(err)
	}
	rows := plan["windows"].([]object)
	if len(rows) != 3 || rows[0]["percent"] != 30.0 || rows[0]["resetsAt"] != now.Unix()+22500 || rows[1]["resetsAt"] != now.AddDate(0, 0, 29).Unix() || rows[2]["percent"] != 17.0 {
		t.Fatal(plan)
	}
	now = time.Date(2026, 3, 8, 1, 0, 0, 0, time.UTC)
	plan, err = AmpPlan("Amp Free: 74% remaining today (resets daily)", now)
	if err != nil || plan["windows"].([]object)[0]["resetsAt"] != now.Add(23*time.Hour).Unix() {
		t.Fatal(plan, err)
	}
	if _, err = AmpPlan("Balance: $125", now); err == nil {
		t.Fatal("balance became quota")
	}
}

func TestDroidPlanUsage(t *testing.T) {
	for _, modern := range []bool{false, true} {
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Header.Get("Authorization") != "Bearer synthetic" || r.Header.Get("x-factory-client") != "web-app" {
				t.Error("invalid request headers")
			}
			switch r.URL.Path {
			case "/api/app/auth/me":
				fmt.Fprint(w, `{"organization":{"subscription":{"factoryTier":"pro_team"}}}`)
			case "/api/billing/limits":
				if modern {
					fmt.Fprint(w, `{"usesTokenRateLimitsBilling":true,"limits":{"standard":{"fiveHour":{"usedPercent":76,"windowEnd":1},"weekly":{"usedPercent":20,"windowEnd":1,"secondsRemaining":0}},"core":{"monthly":{"usedPercent":31,"windowEnd":4000000000000}}}}`)
				} else {
					w.WriteHeader(404)
				}
			case "/api/organization/subscription/usage":
				fmt.Fprint(w, `{"usage":{"endDate":"42000","standard":{"usedRatio":"0.42"},"premium":{"totalAllowance":1000000000000,"userTokens":1}}}`)
			default:
				w.WriteHeader(404)
			}
		}))
		plan, err := droidPlan(t.Context(), "synthetic", server.URL, server.URL)
		server.Close()
		if err != nil || plan["planLabel"] != "Factory Pro Team" {
			t.Fatal(plan, err)
		}
		rows := plan["windows"].([]object)
		if modern {
			if len(rows) != 3 || rows[0]["percent"] != 0.0 || rows[1]["percent"] != 20.0 || rows[2]["resetsAt"] != int64(4000000000) {
				t.Fatal(plan)
			}
		} else if len(rows) != 1 || rows[0]["percent"] != 42.0 || rows[0]["resetsAt"] != int64(42) {
			t.Fatal(plan)
		}
	}
}
