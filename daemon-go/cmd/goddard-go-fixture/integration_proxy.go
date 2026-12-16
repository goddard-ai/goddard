package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// Called before any settings RPC can run; the persisted install token stays
// private to the settings document and is never written to readiness output.
func fixtureProxyToken(ctx context.Context, owner *storage.PartialSettingsOwner) (string, error) {
	if owner == nil {
		return "", errors.New("settings owner is unavailable")
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(owner.Get(), &doc) != nil || doc == nil {
		return "", errors.New("invalid settings document")
	}
	var token string
	if raw := doc["integrations_proxy_token"]; len(raw) > 0 && json.Unmarshal(raw, &token) != nil {
		return "", errors.New("invalid proxy token")
	}
	if token != "" {
		return token, nil
	}
	var random [32]byte
	if _, err := rand.Read(random[:]); err != nil {
		return "", err
	}
	token = "gmi" + hex.EncodeToString(random[:])
	raw, err := json.Marshal(token)
	if err != nil {
		return "", err
	}
	doc["integrations_proxy_token"] = raw
	encoded, err := json.Marshal(doc)
	if err != nil {
		return "", err
	}
	if err = owner.Replace(ctx, encoded, nil); err != nil {
		return "", err
	}
	return token, nil
}
