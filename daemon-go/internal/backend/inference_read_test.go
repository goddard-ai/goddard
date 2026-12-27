package backend

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestInferenceCredentialScopeAndRotation(t *testing.T) {
	ctx := t.Context()
	secrets := storage.NewFileOnlySecretStore(t.TempDir())
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	cache := &transport.ResponseCache{}
	d := transport.Dispatcher{Hub: hub, Cache: cache, Backend: &CandidateSettingsBackend{InferenceSecrets: secrets}}
	req := transport.Request{RequestID: fixtureID, Command: json.RawMessage(`{"type":"getInferenceCredential","provider":"typeSafe"}`)}
	for _, value := range []string{"", "synthetic-one", "synthetic-two", "  "} {
		if value != "" {
			if err := secrets.Store(ctx, "inference.typesafe", value); err != nil {
				t.Fatal("fixture write failed")
			}
		}
		got, err := d.Dispatch(ctx, req, transport.Admission{Primary: true})
		var out struct {
			Payload struct {
				Type       string
				Credential *string
			}
		}
		if err != nil || !got.Executed || json.Unmarshal(got.Outcome, &out) != nil || out.Payload.Type != "inferenceCredential" {
			t.Fatal("credential read failed")
		}
		if value == "" || value == "  " {
			if out.Payload.Credential != nil {
				t.Fatal("missing credential must be null")
			}
		} else if out.Payload.Credential == nil || *out.Payload.Credential != value {
			t.Fatal("stale credential")
		}
		if _, ok := cache.Lookup(fixtureID); ok {
			t.Fatal("credential cached")
		}
	}
	for _, agent := range []string{fixtureID, ""} {
		if agent == "" {
			req.Command = json.RawMessage(`{"type":"getInferenceCredential","provider":"inference.typesafe"}`)
		}
		got, err := d.Dispatch(ctx, req, transport.Admission{AgentTask: agent})
		var out struct{ Status string }
		if err != nil || json.Unmarshal(got.Outcome, &out) != nil || out.Status != "error" {
			t.Fatal("unscoped read accepted")
		}
	}
}
