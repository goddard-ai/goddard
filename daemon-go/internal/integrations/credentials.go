package integrations

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

type CredentialStore interface {
	Read(context.Context, string) (string, bool)
	Store(context.Context, string, string) error
}

// CredentialManager serializes refreshes so concurrent proxy requests cannot
// race rotating refresh tokens. The store owns platform credential selection.
type CredentialManager struct {
	Store  CredentialStore
	Client *http.Client
	Now    func() time.Time
	once   sync.Once
	gate   chan struct{}
}

type oauthCredential struct {
	Kind          string  `json:"kind"`
	ClientID      *string `json:"client_id,omitempty"`
	ClientSecret  *string `json:"client_secret,omitempty"`
	AccessToken   *string `json:"access_token,omitempty"`
	RefreshToken  *string `json:"refresh_token,omitempty"`
	ExpiresAt     *int64  `json:"expires_at,omitempty"`
	TokenEndpoint *string `json:"token_endpoint,omitempty"`
}

// AccessToken returns nil when the credential is absent or an expired OAuth
// token has no refresh token. Returned values and stored documents are secret.
func (m *CredentialManager) AccessToken(ctx context.Context, id string) (*string, error) {
	if m == nil || m.Store == nil {
		return nil, errors.New("integration credentials unavailable")
	}
	m.once.Do(func() { m.gate = make(chan struct{}, 1) })
	select {
	case m.gate <- struct{}{}:
		defer func() { <-m.gate }()
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	raw, ok := m.Store.Read(ctx, id)
	if !ok {
		return nil, nil
	}
	if !utf8.ValidString(raw) || !wirejson.ValidSurrogates([]byte(raw)) {
		return nil, errors.New("stored integration credential is unreadable")
	}
	if !credentialFieldsValid([]byte(raw), "kind") {
		return nil, errors.New("stored integration credential is unreadable")
	}
	var header *struct {
		Kind string `json:"kind"`
	}
	if json.Unmarshal([]byte(raw), &header) != nil || header == nil {
		return nil, errors.New("stored integration credential is unreadable")
	}
	switch header.Kind {
	case "apiKey":
		if !credentialFieldsValid([]byte(raw), "kind", "key") {
			return nil, errors.New("stored integration credential is unreadable")
		}
		var api struct {
			Key *string `json:"key"`
		}
		if json.Unmarshal([]byte(raw), &api) != nil || api.Key == nil {
			return nil, errors.New("stored integration credential is unreadable")
		}
		return api.Key, nil
	case "oAuth":
		if !credentialFieldsValid([]byte(raw), "kind", "client_id", "client_secret", "access_token", "refresh_token", "expires_at", "token_endpoint") {
			return nil, errors.New("stored integration credential is unreadable")
		}
	default:
		return nil, errors.New("stored integration credential is unreadable")
	}
	var credential *oauthCredential
	if json.Unmarshal([]byte(raw), &credential) != nil || credential == nil || credential.ClientID == nil || credential.AccessToken == nil || credential.TokenEndpoint == nil {
		return nil, errors.New("stored integration credential is unreadable")
	}
	now := time.Now()
	if m.Now != nil {
		now = m.Now()
	}
	if credential.ExpiresAt == nil || now.Unix()+30 < *credential.ExpiresAt {
		return credential.AccessToken, nil
	}
	if credential.RefreshToken == nil {
		return nil, nil
	}
	form := url.Values{"grant_type": {"refresh_token"}, "refresh_token": {*credential.RefreshToken}, "client_id": {*credential.ClientID}}
	if credential.ClientSecret != nil {
		form.Set("client_secret", *credential.ClientSecret)
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, *credential.TokenEndpoint, strings.NewReader(form.Encode()))
	if err != nil {
		return nil, errors.New("integration token refresh failed")
	}
	request.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	request.Header.Set("Accept", "application/json")
	client := http.Client{}
	if m.Client != nil {
		client = *m.Client
	}
	client.CheckRedirect = func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	response, err := client.Do(request)
	if err != nil {
		return nil, errors.New("integration token refresh failed")
	}
	defer response.Body.Close()
	if response.StatusCode < 200 || response.StatusCode >= 300 {
		return nil, errors.New("integration token refresh failed")
	}
	body, err := io.ReadAll(response.Body)
	if err != nil || !utf8.Valid(body) || !wirejson.ValidSurrogates(body) {
		return nil, errors.New("integration token refresh failed")
	}
	if !credentialFieldsValid(body, "access_token", "refresh_token", "expires_in") {
		return nil, errors.New("integration token refresh failed")
	}
	var result *struct {
		AccessToken  *string `json:"access_token"`
		RefreshToken *string `json:"refresh_token"`
		ExpiresIn    *int64  `json:"expires_in"`
	}
	if json.Unmarshal(body, &result) != nil || result == nil || result.AccessToken == nil {
		return nil, errors.New("integration token refresh failed")
	}
	credential.AccessToken = result.AccessToken
	if result.RefreshToken != nil {
		credential.RefreshToken = result.RefreshToken
	}
	credential.ExpiresAt = nil
	if result.ExpiresIn != nil {
		refreshedAt := time.Now()
		if m.Now != nil {
			refreshedAt = m.Now()
		}
		expiry := refreshedAt.Unix() + *result.ExpiresIn
		credential.ExpiresAt = &expiry
	}
	encoded, err := json.Marshal(credential)
	if err != nil {
		return nil, errors.New("integration token refresh failed")
	}
	if err = m.Store.Store(ctx, id, string(encoded)); err != nil {
		return nil, errors.New("integration credential persistence failed")
	}
	return credential.AccessToken, nil
}

// Match serde's duplicate-field rejection for known fields while ignoring
// unknown fields; values are never incorporated into errors.
func credentialFieldsValid(raw []byte, names ...string) bool {
	allowed := map[string]bool{}
	for _, name := range names {
		allowed[name] = true
	}
	seen := map[string]bool{}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return false
	}
	for decoder.More() {
		token, err = decoder.Token()
		if err != nil {
			return false
		}
		name, ok := token.(string)
		if !ok {
			return false
		}
		if allowed[name] && seen[name] {
			return false
		}
		seen[name] = true
		var value json.RawMessage
		if decoder.Decode(&value) != nil {
			return false
		}
	}
	if _, err = decoder.Token(); err != nil {
		return false
	}
	var extra any
	return decoder.Decode(&extra) == io.EOF
}

// Remove waits for any refresh to finish before deleting the credential, so a
// completed disconnect cannot be undone by an in-flight refresh in this owner.
func (m *CredentialManager) Remove(ctx context.Context, id string) error {
	if m == nil || m.Store == nil {
		return errors.New("integration credentials unavailable")
	}
	store, ok := m.Store.(interface{ Remove(context.Context, string) })
	if !ok {
		return errors.New("integration credential removal unavailable")
	}
	m.once.Do(func() { m.gate = make(chan struct{}, 1) })
	select {
	case m.gate <- struct{}{}:
		defer func() { <-m.gate }()
	case <-ctx.Done():
		return ctx.Err()
	}
	store.Remove(ctx, id)
	return nil
}

// StoreAPIKey retains the supplied key exactly, as Rust does. The caller
// rejects blank keys before invoking it and must not log the value.
func (m *CredentialManager) StoreAPIKey(ctx context.Context, id, key string) error {
	if m == nil || m.Store == nil {
		return errors.New("integration credentials unavailable")
	}
	m.once.Do(func() { m.gate = make(chan struct{}, 1) })
	select {
	case m.gate <- struct{}{}:
		defer func() { <-m.gate }()
	case <-ctx.Done():
		return ctx.Err()
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	encoded, err := json.Marshal(struct {
		Kind string `json:"kind"`
		Key  string `json:"key"`
	}{"apiKey", key})
	if err != nil {
		return errors.New("invalid integration credential")
	}
	if err = m.Store.Store(ctx, id, string(encoded)); err != nil {
		return errors.New("integration credential persistence failed")
	}
	return nil
}

// StoreOAuth stores an already exchanged credential using the same gate as
// refresh and disconnect. Credential bytes must never be logged.
func (m *CredentialManager) StoreOAuth(ctx context.Context, id string, raw []byte) error {
	if m == nil || m.Store == nil {
		return errors.New("integration credentials unavailable")
	}
	var credential *oauthCredential
	if !utf8.Valid(raw) || !wirejson.ValidSurrogates(raw) || !credentialFieldsValid(raw, "kind", "client_id", "client_secret", "access_token", "refresh_token", "expires_at", "token_endpoint") || json.Unmarshal(raw, &credential) != nil || credential == nil || credential.Kind != "oAuth" || credential.ClientID == nil || credential.AccessToken == nil || credential.TokenEndpoint == nil {
		return errors.New("invalid integration credential")
	}
	m.once.Do(func() { m.gate = make(chan struct{}, 1) })
	select {
	case m.gate <- struct{}{}:
		defer func() { <-m.gate }()
	case <-ctx.Done():
		return ctx.Err()
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	if err := m.Store.Store(ctx, id, string(raw)); err != nil {
		return errors.New("integration credential persistence failed")
	}
	return nil
}
