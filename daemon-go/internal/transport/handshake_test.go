package transport

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestHandshakePolicy(t *testing.T) {
	allowed := map[string]struct{}{"https://app.example": {}}
	tests := []struct {
		name, path, origin, native string
		originPresent              bool
		status                     int
	}{
		{"native without origin", "/v1", "", "", false, 0},
		{"query does not alter path", "/v1?x=1", "", "", false, 0},
		{"allowed origin", "/v1", "https://app.example", "", true, 0},
		{"origin exact match", "/v1", "https://app.example/", "", true, 403},
		{"empty origin is present", "/v1", "", "", true, 403},
		{"native marker", "/v1", "https://other.example", "native", true, 0},
		{"incorrect native marker", "/v1", "https://other.example", "browser", true, 403},
		{"unknown path takes precedence", "/wrong", "https://other.example", "", true, 404},
		{"escaped path is not decoded", "/%76%31", "", "", false, 404},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			req := httptest.NewRequest(http.MethodGet, tt.path, nil)
			if tt.originPresent {
				req.Header.Set("Origin", tt.origin)
			}
			if tt.native != "" {
				req.Header.Set(nativeClientHeader, tt.native)
			}
			got := ValidateHandshake(req, allowed)
			if tt.status == 0 && got != nil {
				t.Fatalf("unexpected rejection: %+v", got)
			}
			if tt.status != 0 && (got == nil || got.Status != tt.status) {
				t.Fatalf("got %+v, want status %d", got, tt.status)
			}
		})
	}
}

func TestTokenMatches(t *testing.T) {
	for _, tt := range []struct {
		expected, candidate string
		matches             bool
	}{
		{"secret", "secret", true}, {"secret", "Secret", false}, {"secret", "secret-extra", false}, {"", "", true},
	} {
		if got := TokenMatches(tt.expected, tt.candidate); got != tt.matches {
			t.Errorf("TokenMatches(%q, %q) = %v", tt.expected, tt.candidate, got)
		}
	}
}
