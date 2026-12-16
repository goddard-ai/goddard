package integrations

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

const oauthCallbackPath = "/oauth/callback"

type oauthMetadata struct {
	AuthorizationEndpoint *string `json:"authorization_endpoint"`
	TokenEndpoint         *string `json:"token_endpoint"`
	RegistrationEndpoint  *string `json:"registration_endpoint"`
}

type oauthResourceMetadata struct {
	Resource             *string  `json:"resource"`
	AuthorizationServers []string `json:"authorization_servers"`
}

// OAuthAuthorizer performs the Rust discovery, PKCE, loopback callback and
// token exchange. OpenURL is injected by the caller and must not log the URL.
// Returned credential bytes contain secrets and must be stored privately.
type OAuthAuthorizer struct {
	Client  *http.Client
	OpenURL func(string) error
	Now     func() time.Time
	Timeout time.Duration
}

func oauthOrigin(u *url.URL) string { return u.Scheme + "://" + u.Host }

func protectedResourceURLs(server *url.URL) []string {
	origin := oauthOrigin(server)
	path := server.EscapedPath()
	if path == "/" {
		path = ""
	}
	result := []string{origin + "/.well-known/oauth-protected-resource" + path}
	if path != "" {
		result = append(result, origin+"/.well-known/oauth-protected-resource")
	}
	return result
}

func authorizationMetadataURLs(issuer string) []string {
	issuer = strings.TrimRight(issuer, "/")
	var result []string
	appendUnique := func(value string) {
		for _, item := range result {
			if item == value {
				return
			}
		}
		result = append(result, value)
	}
	for _, kind := range []string{"oauth-authorization-server", "openid-configuration"} {
		if parsed, err := url.Parse(issuer); err == nil && parsed.Scheme != "" && parsed.Host != "" {
			appendUnique(oauthOrigin(parsed) + "/.well-known/" + kind + strings.TrimRight(parsed.EscapedPath(), "/"))
		}
		appendUnique(issuer + "/.well-known/" + kind)
	}
	return result
}

func (a *OAuthAuthorizer) jsonRequest(ctx context.Context, method, endpoint, contentType string, body io.Reader, follow bool, dest any, fields ...string) error {
	req, err := http.NewRequestWithContext(ctx, method, endpoint, body)
	if err != nil {
		return errors.New("integration authorization request failed")
	}
	req.Header.Set("Accept", "application/json")
	if contentType != "" {
		req.Header.Set("Content-Type", contentType)
	}
	client := http.Client{}
	if a.Client != nil {
		client = *a.Client
	}
	if !follow {
		client.CheckRedirect = func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	}
	response, err := client.Do(req)
	if err != nil {
		return errors.New("integration authorization request failed")
	}
	defer response.Body.Close()
	if (method == http.MethodGet && response.StatusCode != 200) || (method != http.MethodGet && (response.StatusCode < 200 || response.StatusCode >= 300)) {
		return errors.New("integration authorization request failed")
	}
	data, err := io.ReadAll(response.Body)
	if err != nil || !utf8.Valid(data) || !wirejson.ValidSurrogates(data) || !credentialFieldsValid(data, fields...) || json.Unmarshal(data, dest) != nil {
		return errors.New("integration authorization response invalid")
	}
	return nil
}

func (a *OAuthAuthorizer) discoverAS(ctx context.Context, issuer string) (oauthMetadata, error) {
	for _, candidate := range authorizationMetadataURLs(issuer) {
		var metadata oauthMetadata
		if a.jsonRequest(ctx, http.MethodGet, candidate, "", nil, true, &metadata, "authorization_endpoint", "token_endpoint", "registration_endpoint") == nil && metadata.AuthorizationEndpoint != nil && metadata.TokenEndpoint != nil {
			return metadata, nil
		}
		if err := ctx.Err(); err != nil {
			return oauthMetadata{}, err
		}
	}
	return oauthMetadata{}, errors.New("integration authorization metadata unavailable")
}

func (a *OAuthAuthorizer) discover(ctx context.Context, serverURL string) (oauthMetadata, string, error) {
	server, err := url.Parse(serverURL)
	if err != nil || server.Scheme == "" || server.Host == "" {
		return oauthMetadata{}, "", errors.New("invalid integration URL")
	}
	for _, candidate := range protectedResourceURLs(server) {
		var resource oauthResourceMetadata
		if a.jsonRequest(ctx, http.MethodGet, candidate, "", nil, true, &resource, "resource", "authorization_servers") == nil {
			for _, issuer := range resource.AuthorizationServers {
				metadata, err := a.discoverAS(ctx, issuer)
				if err == nil {
					value := serverURL
					if resource.Resource != nil {
						value = *resource.Resource
					}
					return metadata, value, nil
				}
			}
		}
		if err := ctx.Err(); err != nil {
			return oauthMetadata{}, "", err
		}
	}
	metadata, err := a.discoverAS(ctx, oauthOrigin(server)+"/")
	return metadata, serverURL, err
}

func (a *OAuthAuthorizer) register(ctx context.Context, endpoint string) (string, *string, error) {
	doc := map[string]any{"client_name": "Goddard", "redirect_uris": []string{"http://127.0.0.1" + oauthCallbackPath, "http://localhost" + oauthCallbackPath}, "grant_types": []string{"authorization_code", "refresh_token"}, "response_types": []string{"code"}, "token_endpoint_auth_method": "none"}
	raw, _ := json.Marshal(doc)
	var result struct {
		ClientID     *string `json:"client_id"`
		ClientSecret *string `json:"client_secret"`
	}
	if err := a.jsonRequest(ctx, http.MethodPost, endpoint, "application/json", strings.NewReader(string(raw)), false, &result, "client_id", "client_secret"); err != nil || result.ClientID == nil {
		return "", nil, errors.New("integration client registration failed")
	}
	return *result.ClientID, result.ClientSecret, nil
}

func randomOAuthString(size int) (string, error) {
	data := make([]byte, size)
	if _, err := rand.Read(data); err != nil {
		return "", errors.New("integration authorization randomness unavailable")
	}
	return base64.RawURLEncoding.EncodeToString(data), nil
}

// Authorize uses a loopback listener and returns the Rust-compatible stored
// OAuth document. It does not persist credentials or open a browser itself.
func (a *OAuthAuthorizer) Authorize(ctx context.Context, serverURL string, scope *string, clientID, clientSecret *string) ([]byte, error) {
	if a == nil || a.OpenURL == nil {
		return nil, errors.New("integration browser authorization unavailable")
	}
	metadata, resource, err := a.discover(ctx, serverURL)
	if err != nil {
		return nil, err
	}
	var id string
	secret := clientSecret
	if clientID != nil {
		id = *clientID
	} else if metadata.RegistrationEndpoint != nil {
		id, secret, err = a.register(ctx, *metadata.RegistrationEndpoint)
		if err != nil {
			return nil, err
		}
	} else {
		return nil, errors.New("integration requires a registered OAuth client")
	}
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, errors.New("integration callback listener unavailable")
	}
	defer listener.Close()
	verifier, err := randomOAuthString(32)
	if err != nil {
		return nil, err
	}
	state, err := randomOAuthString(16)
	if err != nil {
		return nil, err
	}
	digest := sha256.Sum256([]byte(verifier))
	challenge := base64.RawURLEncoding.EncodeToString(digest[:])
	redirect := fmt.Sprintf("http://localhost:%d%s", listener.Addr().(*net.TCPAddr).Port, oauthCallbackPath)
	authorizeURL, err := url.Parse(*metadata.AuthorizationEndpoint)
	if err != nil || authorizeURL.Scheme == "" || authorizeURL.Host == "" {
		return nil, errors.New("invalid integration authorization endpoint")
	}
	query := authorizeURL.Query()
	query.Add("response_type", "code")
	query.Add("client_id", id)
	query.Add("redirect_uri", redirect)
	query.Add("code_challenge", challenge)
	query.Add("code_challenge_method", "S256")
	query.Add("state", state)
	query.Add("resource", resource)
	if scope != nil {
		query.Add("scope", *scope)
	}
	authorizeURL.RawQuery = query.Encode()
	type callback struct {
		code string
		err  error
	}
	callbacks := make(chan callback, 1)
	server := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		values := r.URL.Query()
		last := func(key string) (string, bool) {
			items, ok := values[key]
			if !ok || len(items) == 0 {
				return "", false
			}
			return items[len(items)-1], true
		}
		code, hasCode := last("code")
		callbackState, hasState := last("state")
		_, hasError := last("error")
		message := "Missing authorization code. You can close this tab and return to Goddard."
		var result callback
		done := true
		if hasError {
			message = "Authorization was denied. You can close this tab and return to Goddard."
			result.err = errors.New("integration authorization denied")
		} else if !hasState || callbackState != state {
			message = "Authorization state mismatch. You can close this tab and return to Goddard."
			result.err = errors.New("integration authorization state mismatch")
		} else if hasCode {
			message = "Connected. You can close this tab and return to Goddard."
			result.code = code
		} else {
			done = false
		}
		w.Header().Set("Content-Type", "text/html")
		_, _ = fmt.Fprintf(w, "<!doctype html><title>Goddard</title><body style=\"font-family:system-ui;padding:3rem\">%s</body>", message)
		if done {
			select {
			case callbacks <- result:
			default:
			}
		}
	})}
	defer server.Close()
	go func() { _ = server.Serve(listener) }()
	if err = a.OpenURL(authorizeURL.String()); err != nil {
		return nil, errors.New("integration browser authorization unavailable")
	}
	timeout := a.Timeout
	if timeout <= 0 {
		timeout = 10 * time.Minute
	}
	wait, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	var code string
	select {
	case result := <-callbacks:
		if result.err != nil {
			return nil, result.err
		}
		code = result.code
	case <-wait.Done():
		return nil, wait.Err()
	}
	form := url.Values{"grant_type": {"authorization_code"}, "code": {code}, "redirect_uri": {redirect}, "client_id": {id}, "code_verifier": {verifier}, "resource": {resource}}
	if secret != nil {
		form.Set("client_secret", *secret)
	}
	var token struct {
		AccessToken  *string `json:"access_token"`
		RefreshToken *string `json:"refresh_token"`
		ExpiresIn    *int64  `json:"expires_in"`
	}
	if err = a.jsonRequest(ctx, http.MethodPost, *metadata.TokenEndpoint, "application/x-www-form-urlencoded", strings.NewReader(form.Encode()), false, &token, "access_token", "refresh_token", "expires_in"); err != nil || token.AccessToken == nil {
		return nil, errors.New("integration token exchange failed")
	}
	credential := oauthCredential{Kind: "oAuth", ClientID: &id, ClientSecret: secret, AccessToken: token.AccessToken, RefreshToken: token.RefreshToken, TokenEndpoint: metadata.TokenEndpoint}
	if token.ExpiresIn != nil {
		now := time.Now()
		if a.Now != nil {
			now = a.Now()
		}
		expiry := now.Unix() + *token.ExpiresIn
		credential.ExpiresAt = &expiry
	}
	encoded, err := json.Marshal(credential)
	if err != nil {
		return nil, errors.New("integration credential encoding failed")
	}
	return encoded, nil
}
