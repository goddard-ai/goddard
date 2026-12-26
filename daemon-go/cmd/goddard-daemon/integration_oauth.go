package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func installIntegrationOAuth(ctx context.Context, settings *backend.CandidateSettingsBackend, path string, credentials *integrations.CredentialManager, stderr io.Writer) (*integrations.OAuthCoordinator, error) {
	type authorizationResult struct {
		Variant    string
		Credential json.RawMessage
	}
	authorizer := &integrations.OAuthAuthorizer{OpenURL: integrations.OpenAuthorizationBrowser}
	coordinator, err := integrations.NewOAuthCoordinator(ctx, func(ctx context.Context, id string) ([]byte, error) {
		snapshot, err := settings.Read()
		if err != nil {
			return nil, err
		}
		items, err := storage.ReadIntegrationSettings(snapshot)
		if err != nil {
			return nil, err
		}
		for _, item := range items {
			if item.ID != id || item.Auth != "needsAuth" {
				continue
			}
			target, scope, err := integrations.CatalogAuthorizationTarget(snapshot, id)
			if err != nil {
				return nil, err
			}
			credential, err := authorizer.Authorize(ctx, target, scope, nil, nil)
			if err != nil {
				return nil, err
			}
			return json.Marshal(authorizationResult{Variant: item.VariantID, Credential: credential})
		}
		return nil, errors.New("integration is not pending authorization")
	}, func(ctx context.Context, id string, result []byte) error {
		var authorized authorizationResult
		if err := json.Unmarshal(result, &authorized); err != nil {
			return err
		}
		return settings.CompleteIntegrationAuth(func(current []byte) (json.RawMessage, error) {
			return storage.CompleteCandidateIntegrationAuth(path, current, id, authorized.Variant, func() error {
				return credentials.StoreOAuth(ctx, id, authorized.Credential)
			})
		})
	}, func() {}, func(string, error) {
		fmt.Fprintln(stderr, "integration browser authorization failed")
		codec := storage.PartialDaemonSettingsCodec{}
		_ = settings.CompleteIntegrationAuth(codec.PublicDocument)
	})
	if err != nil {
		return nil, err
	}
	settings.BeginIntegrationAuth = func(id string) error {
		if _, err := integrations.CatalogVariantID(id, ""); err != nil {
			return err
		}
		return coordinator.Begin(id)
	}
	return coordinator, nil
}
