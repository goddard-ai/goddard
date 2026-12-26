package backend

import (
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestPairingPersistsApprovedCredentialsAndRevocation(t *testing.T) {
	ctx := t.Context()
	path := filepath.Join(t.TempDir(), "paired-clients.json")
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	pairing, err := OpenPairing(path, "fixture-host", hub, nil)
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	decisions := make(chan transport.PairDecision, 1)
	go func() { decisions <- pairing.Pair(ctx, "Fixture device") }()
	var pending struct{ Pending []struct{ RequestID string } }
	select {
	case event := <-sub.Messages:
		if event.Type != "pairingChanged" {
			t.Fatalf("unexpected pairing event: %s", event.Type)
		}
		if err := json.Unmarshal(event.Pairing, &pending); err != nil || len(pending.Pending) != 1 {
			t.Fatalf("invalid pending pair snapshot: %v", err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("no pending pair state was published")
	}
	request := transport.Request{Command: json.RawMessage(`{"type":"respondPairRequest","accept":true,"requestId":"` + pending.Pending[0].RequestID + `"}`)}
	if _, err := pairing.Handle(ctx, request, "scoped-agent"); err == nil {
		t.Fatal("scoped agent approved a pairing request")
	}
	if _, err := pairing.Handle(ctx, request, ""); err != nil {
		t.Fatal(err)
	}
	decision := <-decisions
	if !decision.Granted || decision.Token == "" {
		t.Fatal("approved client did not receive credentials")
	}
	reopened, err := OpenPairing(path, "fixture-host", hub, nil)
	if err != nil || !reopened.Paired(decision.Token) || reopened.Paired("unknown-fixture-token") {
		t.Fatal("reopened pairing service did not authenticate only the approved token")
	}
	reply, err := reopened.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"getPairing"}`)}, "")
	if err != nil || strings.Contains(string(reply), decision.Token) {
		t.Fatal("pairing state did not preserve credential privacy")
	}
	var state struct {
		Payload struct {
			State struct{ Clients []struct{ ClientID string } }
		}
	}
	if err := json.Unmarshal(reply, &state); err != nil || len(state.Payload.State.Clients) != 1 {
		t.Fatalf("invalid public pairing state: %v", err)
	}
	if _, err := reopened.Handle(ctx, transport.Request{Command: json.RawMessage(`{"type":"revokePairedClient","clientId":"` + state.Payload.State.Clients[0].ClientID + `"}`)}, ""); err != nil {
		t.Fatal(err)
	}
	reopened, err = OpenPairing(path, "fixture-host", nil, nil)
	if err != nil || reopened.Paired(decision.Token) {
		t.Fatal("revocation did not survive reopen")
	}
}
