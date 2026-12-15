// Package transport implements the daemon's client transport contracts.
package transport

import (
	"crypto/subtle"
	"net/http"
)

const nativeClientHeader = "X-Waku-Client"

// HandshakeRejection describes the HTTP response sent before a WebSocket upgrade.
type HandshakeRejection struct {
	Status  int
	Message string
}

// ValidateHandshake applies the daemon's endpoint and origin policy. As in the
// Rust server, an absent Origin is allowed, while a present Origin must match
// exactly unless the caller supplies the native-client marker. The marker is
// not authentication; clients must still authenticate after the upgrade.
func ValidateHandshake(req *http.Request, allowedOrigins map[string]struct{}) *HandshakeRejection {
	// Rust's http::Uri::path returns the escaped path, without the query.
	if req.URL.EscapedPath() != "/v1" {
		return &HandshakeRejection{http.StatusNotFound, "unknown daemon endpoint"}
	}
	if origins, present := req.Header[http.CanonicalHeaderKey("Origin")]; present && len(origins) != 0 {
		origin := origins[0]
		_, allowed := allowedOrigins[origin]
		if (!allowed || !visibleASCII(origin)) && req.Header.Get(nativeClientHeader) != "native" {
			return &HandshakeRejection{http.StatusForbidden, "WebSocket origin is not allowed"}
		}
	}
	return nil
}

// HeaderValue::to_str in the Rust HTTP implementation requires visible ASCII.
func visibleASCII(value string) bool {
	for i := 0; i < len(value); i++ {
		if value[i] < 32 || value[i] >= 127 {
			return false
		}
	}
	return true
}

// TokenMatches compares the primary bearer credential without data-dependent
// byte comparisons. Length is observable, matching the Rust implementation.
func TokenMatches(expected, candidate string) bool {
	return subtle.ConstantTimeCompare([]byte(expected), []byte(candidate)) == 1
}
