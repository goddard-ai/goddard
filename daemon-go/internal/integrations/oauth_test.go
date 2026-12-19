package integrations

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestOAuthDiscoveryPathsMatchRust(t *testing.T) {
	server, _ := url.Parse("https://example.invalid/v2/mcp?x=1")
	want := []string{"https://example.invalid/.well-known/oauth-protected-resource/v2/mcp", "https://example.invalid/.well-known/oauth-protected-resource"}
	if !reflect.DeepEqual(protectedResourceURLs(server), want) {
		t.Fatal("resource discovery candidates differ")
	}
	want = []string{"https://example.invalid/.well-known/oauth-authorization-server/tenant", "https://example.invalid/tenant/.well-known/oauth-authorization-server", "https://example.invalid/.well-known/openid-configuration/tenant", "https://example.invalid/tenant/.well-known/openid-configuration"}
	if !reflect.DeepEqual(authorizationMetadataURLs("https://example.invalid/tenant/"), want) {
		t.Fatal("authorization metadata candidates differ")
	}
}

func TestOAuthAuthorizationWithLocalServers(t *testing.T) {
	var server *httptest.Server
	var mu sync.Mutex
	var challenge, redirectURI string
	server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/.well-known/oauth-protected-resource/v2/mcp":
			_, _ = fmt.Fprintf(w, `{"resource":%q,"authorization_servers":[%q]}`, server.URL+"/resource", server.URL+"/tenant")
		case "/.well-known/oauth-authorization-server/tenant":
			_, _ = fmt.Fprintf(w, `{"authorization_endpoint":%q,"token_endpoint":%q,"registration_endpoint":%q}`, server.URL+"/authorize", server.URL+"/token", server.URL+"/register")
		case "/register":
			var doc struct {
				Redirects []string `json:"redirect_uris"`
			}
			if json.NewDecoder(r.Body).Decode(&doc) != nil || !reflect.DeepEqual(doc.Redirects, []string{"http://127.0.0.1/oauth/callback", "http://localhost/oauth/callback"}) {
				t.Error("invalid client registration")
			}
			_, _ = fmt.Fprint(w, `{"client_id":"synthetic-client","client_secret":"synthetic-secret"}`)
		case "/token":
			if r.ParseForm() != nil {
				t.Error("invalid token form")
			}
			digest := sha256.Sum256([]byte(r.Form.Get("code_verifier")))
			mu.Lock()
			expectedChallenge, expectedRedirect := challenge, redirectURI
			mu.Unlock()
			if r.Form.Get("grant_type") != "authorization_code" || r.Form.Get("code") != "synthetic-code" || r.Form.Get("client_id") != "synthetic-client" || r.Form.Get("client_secret") != "synthetic-secret" || r.Form.Get("resource") != server.URL+"/resource" || r.Form.Get("redirect_uri") != expectedRedirect || base64.RawURLEncoding.EncodeToString(digest[:]) != expectedChallenge {
				t.Error("invalid authorization code exchange")
			}
			_, _ = fmt.Fprint(w, `{"access_token":"synthetic-access","refresh_token":"synthetic-refresh","expires_in":120}`)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()
	authorizer := &OAuthAuthorizer{Now: func() time.Time { return time.Unix(1000, 0) }, Timeout: 5 * time.Second, OpenURL: func(raw string) error {
		parsed, err := url.Parse(raw)
		if err != nil {
			return err
		}
		query := parsed.Query()
		if parsed.Path != "/authorize" || query.Get("scope") != "read" || query.Get("code_challenge_method") != "S256" || query.Get("resource") != server.URL+"/resource" {
			return fmt.Errorf("invalid authorization URL")
		}
		mu.Lock()
		challenge = query.Get("code_challenge")
		redirectURI = query.Get("redirect_uri")
		mu.Unlock()
		callback, err := url.Parse(query.Get("redirect_uri"))
		if err != nil {
			return err
		}
		values := callback.Query()
		values.Set("state", query.Get("state"))
		values.Set("code", "synthetic-code")
		callback.RawQuery = values.Encode()
		response, err := http.Get(callback.String())
		if err != nil {
			return err
		}
		_ = response.Body.Close()
		return nil
	}}
	scope := "read"
	raw, err := authorizer.Authorize(context.Background(), server.URL+"/v2/mcp", &scope, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	var credential oauthCredential
	if json.Unmarshal(raw, &credential) != nil || credential.Kind != "oAuth" || credential.AccessToken == nil || *credential.AccessToken != "synthetic-access" || credential.RefreshToken == nil || *credential.RefreshToken != "synthetic-refresh" || credential.ExpiresAt == nil || *credential.ExpiresAt != 1120 {
		t.Fatal("OAuth credential differs")
	}
}

func TestOAuthRejectsStateMismatchWithoutTokenExchange(t *testing.T) {
	var server *httptest.Server
	server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.Contains(r.URL.Path, "oauth-protected-resource") {
			http.NotFound(w, r)
			return
		}
		if strings.Contains(r.URL.Path, "oauth-authorization-server") {
			_, _ = fmt.Fprintf(w, `{"authorization_endpoint":%q,"token_endpoint":%q}`, server.URL+"/authorize", server.URL+"/token")
			return
		}
		t.Error("unexpected token exchange")
	}))
	defer server.Close()
	authorizer := &OAuthAuthorizer{Timeout: 5 * time.Second, OpenURL: func(raw string) error {
		parsed, _ := url.Parse(raw)
		callback, _ := url.Parse(parsed.Query().Get("redirect_uri"))
		q := callback.Query()
		q.Set("state", "wrong")
		q.Set("code", "synthetic")
		callback.RawQuery = q.Encode()
		response, err := http.Get(callback.String())
		if err == nil {
			_ = response.Body.Close()
		}
		return err
	}}
	clientID := "synthetic-client"
	if _, err := authorizer.Authorize(context.Background(), server.URL, nil, &clientID, nil); err == nil {
		t.Fatal("mismatched state accepted")
	}
}

func TestOAuthRejectsAmbiguousDiscoveryAndRegistration(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			_, _ = fmt.Fprint(w, `{"client_id":"first","client_id":"second"}`)
			return
		}
		_, _ = fmt.Fprint(w, `{"authorization_endpoint":"https://one.invalid","authorization_endpoint":"https://two.invalid","token_endpoint":"https://token.invalid"}`)
	}))
	defer server.Close()
	authorizer := &OAuthAuthorizer{}
	if _, err := authorizer.discoverAS(context.Background(), server.URL); err == nil {
		t.Fatal("ambiguous authorization endpoint accepted")
	}
	if _, _, err := authorizer.register(context.Background(), server.URL); err == nil {
		t.Fatal("ambiguous client registration accepted")
	}
}

func TestOAuthDiscoveryCatalogEndpoints(t *testing.T) {
	for server, want := range map[string][]string{
		"https://mcp.atlassian.com/v2/mcp": {"https://mcp.atlassian.com/.well-known/oauth-protected-resource/v2/mcp", "https://mcp.atlassian.com/.well-known/oauth-protected-resource"},
		"https://mcp.stripe.com":           {"https://mcp.stripe.com/.well-known/oauth-protected-resource"},
	} {
		u, err := url.Parse(server)
		if err != nil {
			t.Fatal(err)
		}
		if got := protectedResourceURLs(u); !reflect.DeepEqual(got, want) {
			t.Errorf("%s: got %v want %v", server, got, want)
		}
	}
	want := []string{
		"https://auth.monday.com/.well-known/oauth-authorization-server/mcp",
		"https://auth.monday.com/mcp/.well-known/oauth-authorization-server",
		"https://auth.monday.com/.well-known/openid-configuration/mcp",
		"https://auth.monday.com/mcp/.well-known/openid-configuration",
	}
	if got := authorizationMetadataURLs("https://auth.monday.com/mcp"); !reflect.DeepEqual(got, want) {
		t.Errorf("got %v want %v", got, want)
	}
}

func TestOAuthHTTPResponseSelection(t *testing.T) {
	const final = `{"ok":true}`
	for _, tc := range []struct{ name, body string }{
		{"redirect", final},
		{"interim", "body"},
		{"body separator", "part\r\n\r\nnot HTTP 404 here"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if tc.name == "redirect" && r.URL.Path != "/next" {
					w.Header().Set("Location", "/next")
					w.WriteHeader(http.StatusFound)
					return
				}
				if tc.name == "interim" {
					w.WriteHeader(http.StatusContinue)
				}
				w.Header().Set("Content-Type", "application/json")
				_, _ = io.WriteString(w, tc.body)
			}))
			defer server.Close()
			// Observe the HTTP body before OAuth rejects the two non-JSON parser fixtures.
			client := server.Client()
			transport := client.Transport
			var observed, finalPath string
			client.Transport = roundTripFunc(func(req *http.Request) (*http.Response, error) {
				resp, err := transport.RoundTrip(req)
				if err != nil || resp.StatusCode != http.StatusOK {
					return resp, err
				}
				raw, err := io.ReadAll(resp.Body)
				_ = resp.Body.Close()
				if err != nil {
					return nil, err
				}
				observed = string(raw)
				finalPath = req.URL.Path
				resp.Body = io.NopCloser(strings.NewReader(observed))
				return resp, nil
			})
			auth := OAuthAuthorizer{Client: client}
			var decoded map[string]bool
			err := auth.jsonRequest(t.Context(), http.MethodGet, server.URL, "", nil, true, &decoded, "ok")
			if observed != tc.body {
				t.Fatalf("final HTTP 200 body %q, want %q", observed, tc.body)
			}
			if tc.body == final {
				if err != nil || !decoded["ok"] || finalPath != "/next" {
					t.Fatalf("redirect did not deliver the final JSON: %v", err)
				}
			} else if err == nil {
				t.Fatal("non-JSON body accepted as metadata")
			}
		})
	}
}
