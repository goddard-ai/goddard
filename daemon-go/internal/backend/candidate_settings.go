package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

// CandidateSettingsBackend serves settings for desktop startup without
// migrating the document or absorbing credentials.
type CandidateSettingsBackend struct {
	RefreshIntegrations     func()
	ComputerRuntime         *StableRuntimeBackend
	ComputerUsePrincipal    func(context.Context, string) (bool, error)
	PlanProviders           *FixtureProviderProbeBackend
	resetCreditMu           sync.Mutex
	evalTransport           http.RoundTripper
	Usage                   *usage.Scanner
	InferenceSecrets        storage.InferenceCredentialStore
	Read                    func() ([]byte, error)
	Write                   func(ctx context.Context, current, proposed []byte) (json.RawMessage, error)
	Hub                     *transport.Hub
	CustomCommands          *CustomCommandBackend
	EvalLogPath             string
	SetIntegrationProviders func(current []byte, id string, providers json.RawMessage) (json.RawMessage, error)
	BeginIntegrationAuth    func(string) error
	ConnectIntegration      func(context.Context, []byte, string, string, string, json.RawMessage) (json.RawMessage, error)
	DisconnectIntegration   func(context.Context, []byte, string) (json.RawMessage, error)
	mu                      sync.Mutex
	Fallback                transport.RequestBackend
}

func (b *CandidateSettingsBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err := json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	if kind == "agentComputerUse" || kind == "agentComputerUseRun" || kind == "agentComputerUseReset" {
		return b.stableComputerUse(ctx, request, agent, kind)
	}
	if kind == "probeComputerPermissions" {
		if agent != "" {
			return nil, errors.New("computer permissions require user authority")
		}
		return b.probeComputerPermissions(ctx, request.Command)
	}
	if kind == "agentListModels" {
		return b.agentModelOptions(ctx)
	}
	if kind == "routeTask" {
		if agent != "" {
			return nil, errors.New("task routing requires user authority")
		}
		return b.routeTask(ctx, request.Command)
	}
	if kind == "evaluate" || kind == "testEvalConnection" {
		if agent != "" {
			return nil, errors.New("evaluation requires user authority")
		}
		return b.evaluate(ctx, request.Command, kind == "testEvalConnection")
	}
	if (kind == "fetchPlanUsage" || kind == "consumeCodexResetCredit") && b.Usage != nil {
		if agent != "" {
			return nil, errors.New("plan usage requires user authority")
		}
		reply, err := b.planUsage(ctx, kind, request.Command)
		var localized *usage.PlanError
		if errors.As(err, &localized) {
			return json.Marshal(map[string]any{"status": "error", "error": map[string]any{"message": err.Error(), "i18n": localized}})
		}
		return reply, err
	}
	if kind == "loadUsageHistory" && b.Usage != nil {
		if agent != "" {
			return nil, errors.New("usage history requires user authority")
		}
		fields, err := exactObject(request.Command, "type", "window", "projectRoots")
		if err != nil {
			return nil, err
		}
		var roots []string
		if json.Unmarshal(fields["projectRoots"], &roots) != nil || roots == nil {
			return nil, errors.New("invalid usage project roots")
		}
		history, err := b.Usage.Scan(ctx, fields["window"], roots)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "usageHistory", "history": history}})
	}
	if kind == "getInferenceCredential" {
		if agent != "" {
			return nil, errors.New("inference credentials require user authority")
		}
		fields, err := exactObject(request.Command, "type", "provider")
		if err != nil {
			return nil, err
		}
		var provider string
		if json.Unmarshal(fields["provider"], &provider) != nil {
			return nil, errors.New("invalid inference provider")
		}
		credential, err := storage.ReadInferenceCredential(ctx, b.InferenceSecrets, provider)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "inferenceCredential", "credential": credential}})
	}
	if kind == "recordRouteClass" || kind == "recordRouteOverride" {
		if agent != "" {
			return nil, errors.New("route records require user authority")
		}
		return b.recordRoute(kind, request.Command)
	}
	if isCustomCommand(kind) && b.CustomCommands != nil {
		b.mu.Lock()
		defer b.mu.Unlock()
		return b.CustomCommands.Handle(ctx, request, agent)
	}
	if kind != "getSettings" && kind != "updateSettings" && kind != "loadEvalUsage" && kind != "listIntegrations" && kind != "setIntegrationProviders" && kind != "disconnectIntegration" && kind != "connectIntegration" && kind != "startIntegrationAuth" {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	names := []string{"type"}
	if kind == "updateSettings" {
		names = append(names, "settings")
	}
	if kind == "setIntegrationProviders" {
		names = append(names, "id", "providers")
	}
	if kind == "disconnectIntegration" || kind == "startIntegrationAuth" {
		names = append(names, "id")
	}
	if kind == "connectIntegration" {
		names = append(names, "id", "variantId", "providers", "apiKey")
	}
	fields, err = exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if kind == "loadEvalUsage" {
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "evalUsage", "stats": readEvalUsage(b.EvalLogPath),
		}})
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	raw, err := b.Read()
	if err != nil {
		return nil, err
	}
	if kind == "updateSettings" || kind == "setIntegrationProviders" || kind == "disconnectIntegration" || kind == "connectIntegration" || kind == "startIntegrationAuth" {
		if b.Hub == nil {
			return nil, errors.New("settings writes are unavailable")
		}
		var updated json.RawMessage
		var authorizeID *string
		switch kind {
		case "setIntegrationProviders":
			var id *string
			if json.Unmarshal(fields["id"], &id) != nil || id == nil || len(fields["providers"]) == 0 {
				return nil, errors.New("invalid integration provider request")
			}
			if b.SetIntegrationProviders == nil {
				return nil, errors.New("integration provider delivery is unavailable")
			}
			updated, err = b.SetIntegrationProviders(raw, *id, fields["providers"])
		case "connectIntegration":
			var id, variant, key *string
			if json.Unmarshal(fields["id"], &id) != nil || id == nil || json.Unmarshal(fields["variantId"], &variant) != nil || variant == nil || len(fields["providers"]) == 0 {
				return nil, errors.New("invalid integration connect request")
			}
			if rawKey := fields["apiKey"]; len(rawKey) != 0 && json.Unmarshal(rawKey, &key) != nil {
				return nil, errors.New("invalid integration API key")
			}
			if key == nil || strings.TrimSpace(*key) == "" {
				if b.BeginIntegrationAuth == nil {
					return nil, errors.New("integration browser authorization is unavailable")
				}
				empty := ""
				key, authorizeID = &empty, id
			}
			if b.ConnectIntegration == nil {
				return nil, errors.New("integration connect is unavailable")
			}
			updated, err = b.ConnectIntegration(ctx, raw, *id, *variant, *key, fields["providers"])
		case "startIntegrationAuth":
			var id *string
			if json.Unmarshal(fields["id"], &id) != nil || id == nil {
				return nil, errors.New("invalid integration authorization request")
			}
			if b.BeginIntegrationAuth == nil {
				return nil, errors.New("integration browser authorization is unavailable")
			}
			if err := b.BeginIntegrationAuth(*id); err != nil {
				return nil, err
			}
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		case "disconnectIntegration":
			var id *string
			if json.Unmarshal(fields["id"], &id) != nil || id == nil {
				return nil, errors.New("invalid integration disconnect request")
			}
			if b.DisconnectIntegration == nil {
				return nil, errors.New("integration disconnect is unavailable")
			}
			updated, err = b.DisconnectIntegration(ctx, raw, *id)
		default:
			if b.Write == nil {
				return nil, errors.New("settings writes are unavailable")
			}
			updated, err = b.Write(ctx, raw, fields["settings"])
		}
		if err != nil {
			return nil, err
		}
		if kind == "updateSettings" && b.ComputerRuntime != nil {
			b.ComputerRuntime.updateComputerAccess(raw, updated)
		}
		if b.RefreshIntegrations != nil {
			b.RefreshIntegrations()
		}
		_ = b.Hub.BroadcastSettingsChanged(updated, transport.SubscriptionFromContext(ctx))
		if authorizeID != nil {
			if err := b.BeginIntegrationAuth(*authorizeID); err != nil {
				return nil, err
			}
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}

	if kind == "listIntegrations" {
		return integrationCatalogResponse(raw)
	}
	codec := storage.PartialDaemonSettingsCodec{}
	settings, err := codec.PublicDocument(raw)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "settings", "settings": settings}})
}

// CompleteIntegrationAuth serializes a background authorization result with
// the desktop's settings changes.
func (b *CandidateSettingsBackend) CompleteIntegrationAuth(commit func([]byte) (json.RawMessage, error)) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	current, err := b.Read()
	if err != nil {
		return err
	}
	updated, err := commit(current)
	if err != nil {
		return err
	}
	if b.RefreshIntegrations != nil {
		b.RefreshIntegrations()
	}
	return b.Hub.BroadcastSettingsChanged(updated, nil)
}
