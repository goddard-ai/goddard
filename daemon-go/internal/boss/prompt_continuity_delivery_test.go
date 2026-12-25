package boss

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestPromptContinuityDeliveryBindings(t *testing.T) {
	const attempt = `{"deliveryId":"d","sessionId":"10000000-0000-4000-8000-000000000001","generation":1,"runtimeId":"10000000-0000-4000-8000-000000000002","attemptId":"10000000-0000-4000-8000-000000000003","packageDigest":"506658664ec2b6a8cbe2f34021748236e2e2c955a1063a23a3044251c5ee4268"}`
	const pkg = `{"identityRevision":"rev","scope":"coordinator","instructions":"hello <Boss>","context":"x"}`
	delivery := `{"deliveryId":"d","sessionId":"10000000-0000-4000-8000-000000000001","generation":1,"kind":"sessionHandoff","status":"accepted","attempts":1,"createdAt":1,"updatedAt":2,"package":` + pkg + `,"attempt":` + attempt + `}`
	receipt := `{"attempt":` + attempt + `,"native_session":"session","native_request":"request"}`
	valid := `{"deliveries":[` + delivery + `],"providerReceipts":[` + receipt + `]}`
	path := filepath.Join(t.TempDir(), "continuity.json")
	check := func(name, content string, want bool) {
		t.Helper()
		if err := os.WriteFile(path, []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
		_, err := LoadPromptContinuity(path)
		if (err == nil) != want {
			t.Fatalf("%s: error %v, want accepted=%v", name, err, want)
		}
	}
	check("accepted package and receipt", valid, true)
	check("submitted without receipt", `{"deliveries":[`+strings.Replace(delivery, `"status":"accepted"`, `"status":"submitted"`, 1)+`]}`, true)
	check("legacy delivery", `{"deliveries":[`+strings.Replace(delivery, `,"package":`+pkg+`,"attempt":`+attempt, "", 1)+`]}`, true)
	check("history and rotation request", `{"clearedNotificationIds":["10000000-0000-4000-8000-000000000001"],"compactionIncidents":[{"sessionId":"10000000-0000-4000-8000-000000000001","detectedAt":1,"detail":"older"},{"sessionId":"10000000-0000-4000-8000-000000000001","detectedAt":2,"detail":"new","fenced":false}],"rotationRequest":{"requestedAt":3,"reason":"refresh"}}`, true)
	check("invalid incident fence", `{"compactionIncidents":[{"sessionId":"10000000-0000-4000-8000-000000000001","detectedAt":1,"detail":"bad","fenced":null}]}`, false)
	check("package changed", strings.Replace(valid, `hello <Boss>`, `hello <Other>`, 1), false)
	check("receipt does not match", strings.Replace(valid, `"native_request":"request"`, `"native_request":""`, 1), false)
	check("receipt without accepted delivery", strings.Replace(valid, `"status":"accepted"`, `"status":"submitted"`, 1), false)
	check("attempt without package", strings.Replace(valid, `,"package":`+pkg, "", 1), false)
	check("prepared with attempt", strings.Replace(valid, `"status":"accepted"`, `"status":"prepared"`, 1), false)
	check("duplicate binding field", strings.Replace(valid, `"generation":1`, `"generation":1,"generation":2`, 1), false)
	check("case altered field", strings.Replace(valid, `"deliveryId":"d"`, `"DeliveryId":"d"`, 1), false)
}

func TestPromptContinuityPackageUsesRustJSONEncoding(t *testing.T) {
	raw := []byte(`{"identityRevision":"修訂\u2028","scope":"planning","instructions":"line\n\"<&>","context":"𐐷"}`)
	digest, err := continuityPackageDigest(raw)
	if err != nil || digest != "ff9b1170679429e8fe078705535b71104d70b06ede77d596a9d73ac324891c59" {
		t.Fatalf("package digest %q: %v", digest, err)
	}
}
