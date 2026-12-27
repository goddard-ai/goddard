package usage

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestKimiPlanCredentialScope(t *testing.T) {
	home := t.TempDir()
	env := map[string]string{"KIMI_CODE_HOME": home}
	path := filepath.Join(home, "credentials", "kimi-code.json")
	if err := os.Mkdir(filepath.Dir(path), 0700); err != nil {
		t.Fatal(err)
	}
	for _, expiry := range []string{"1", "4000000000"} {
		if err := os.WriteFile(path, []byte(fmt.Sprintf(`{"access_token":"fixture","expires_at":%s}`, expiry)), 0600); err != nil {
			t.Fatal(err)
		}
		if (kimiFileToken(env) == "fixture") != (expiry != "1") {
			t.Fatal("wrong expiry policy")
		}
	}
	env["KIMI_CODE_OAUTH_HOST"] = ""
	if kimiFileToken(env) != "" {
		t.Fatal("used regional token with override")
	}
	for _, base := range []string{"http://example.test", "https://name@example.test", "https:///path"} {
		if _, err := kimiEndpoint(base); err == nil {
			t.Fatal("accepted unsafe base")
		}
	}
	for _, suffix := range []string{"", "/coding/", "/coding/v1/"} {
		if got, err := kimiEndpoint("https://example.test" + suffix); err != nil || got != "https://example.test/coding/v1/usages" {
			t.Fatal(got, err)
		}
	}
}

func TestKimiPlanCodeAndWeb(t *testing.T) {
	body := object{"user": object{"membership": object{"level": "LEVEL_ADVANCED"}}, "usage": object{"limit": "40", "remaining": "10"}, "usages": object{"limit_month_total": object{"used_ratio": "1.2", "resetAt": "1970-01-01T00:00:42Z"}}}
	plan := kimiCodePlan(body)
	rows := plan["windows"].([]object)
	if plan["planLabel"] != "Allegro" || len(rows) != 2 || rows[0]["percent"] != 75.0 || rows[1]["percent"] != 100.0 || rows[1]["resetsAt"] != int64(42) {
		t.Fatal(plan)
	}
	body["version"] = object{}
	if kimiCodePlan(body)["planLabel"] != "LEVEL_ADVANCED" {
		t.Fatal("unknown version remapped")
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != "POST" || r.Header.Get("Authorization") != "Bearer synthetic" || r.Header.Get("Cookie") != "kimi-auth=synthetic" || r.Header.Get("Connect-Protocol-Version") != "1" {
			t.Error("invalid web request")
		}
		if strings.HasSuffix(r.URL.Path, "/GetUsages") {
			fmt.Fprint(w, `{"usages":[{"scope":"other","detail":{"limit":"10","used":"4"}},{"scope":"FEATURE_CODING","limits":[{"window":{"duration":"5","timeUnit":"TIME_UNIT_HOUR"},"detail":{"limit":20,"used":17}},{"detail":{"limit":1,"used":0}}]}]}`)
			return
		}
		fmt.Fprint(w, `{"subscription":{"active":true,"status":"SUBSCRIPTION_STATUS_ACTIVE","goods":{"title":" Pro "}}}`)
	}))
	defer server.Close()
	plan, err := kimiWebPlan(t.Context(), server.URL, "synthetic")
	if err != nil {
		t.Fatal(err)
	}
	rows = plan["windows"].([]object)
	if plan["planLabel"] != "Pro" || len(rows) != 1 || rows[0]["label"] != "5-hour limit" || rows[0]["percent"] != 85.0 {
		t.Fatal(plan)
	}
}
