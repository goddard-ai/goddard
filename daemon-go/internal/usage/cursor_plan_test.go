package usage

import (
	"database/sql"
	"encoding/base64"
	"encoding/binary"
	"fmt"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"
	"time"
	"unicode/utf16"
)

func TestCursorPlanAccount(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.vscdb")
	db, err := sql.Open("sqlite3", path)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err = db.Exec("CREATE TABLE ItemTable (key TEXT PRIMARY KEY,value BLOB)"); err != nil {
		t.Fatal(err)
	}
	for _, expired := range []bool{false, true} {
		expiry := time.Now().Unix() + 3600
		if expired {
			expiry = 1
		}
		claims := fmt.Sprintf(`{"sub":"fixture|example","exp":%d}`, expiry)
		token := "ey." + base64.RawURLEncoding.EncodeToString([]byte(claims)) + ".fixture"
		raw, err := binary.Append(nil, binary.LittleEndian, utf16.Encode([]rune(token)))
		if err != nil {
			t.Fatal(err)
		}
		if _, err = db.Exec("INSERT OR REPLACE INTO ItemTable VALUES ('cursorAuth/accessToken',?)", raw); err != nil {
			t.Fatal(err)
		}
		id, got, err := cursorAccount(t.Context(), path)
		if expired {
			if err == nil || got != "" {
				t.Fatal("expired session was accepted")
			}
		} else if err != nil || id != "example" || got != token {
			t.Fatal("failed to decode synthetic session")
		}
	}
}

func TestCursorPlanSummaryAndFallback(t *testing.T) {
	rows := cursorSummary(object{"individualUsage": object{"plan": object{"totalPercentUsed": "38"}, "onDemand": object{"enabled": true, "limit": "50", "used": "25"}}, "teamUsage": object{"pooled": object{"used": "2", "limit": "3"}}})
	if len(rows) != 2 || rows[0]["percent"] != 38.0 || rows[1]["percent"] != 50.0 {
		t.Fatal(rows)
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Cookie") != "WorkosCursorSessionToken=example%3A%3Afixture" {
			t.Error("missing session cookie")
		}
		if r.URL.Path == "/usage-summary" {
			fmt.Fprint(w, `{"membershipType":"pro_plus"}`)
			return
		}
		if r.URL.Query().Get("user") != "example" {
			t.Error("missing user")
		}
		fmt.Fprint(w, `{"startOfMonth":"2028-01-31","gpt-4":{"numRequestsTotal":23,"maxRequestUsage":50},"other":{"numRequests":99,"maxRequestUsage":100}}`)
	}))
	defer server.Close()
	plan, err := cursorPlan(t.Context(), "example", "fixture", server.URL)
	if err != nil {
		t.Fatal(err)
	}
	row := plan["windows"].([]object)[0]
	if plan["planLabel"] != "Cursor Pro+" || row["percent"] != 46.0 || row["resetsAt"] != time.Date(2028, 2, 29, 0, 0, 0, 0, time.UTC).Unix() {
		t.Fatal(plan)
	}
}
