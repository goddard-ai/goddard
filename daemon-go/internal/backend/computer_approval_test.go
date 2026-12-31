package backend

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestComputerApprovalLifecycle(t *testing.T) {
	for _, tc := range []struct{ scope, bundle, option, want string }{
		{"app:org.example", "org.example", "always", "always"},
		{"browser:existing-profile", "", "always", "deny"},
		{"desktop", "", "task", "task"},
		{"clipboard", "", "unknown", "deny"},
		{"browser", "", "withdraw", ""},
		{"desktop", "", "cancel", ""},
	} {
		t.Run(tc.scope+"-"+tc.option, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			hub.BeginRuntime(fixtureID, fixtureProject)
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			dir := t.TempDir()
			a := computerApprovals{hub: hub, task: fixtureID, runtime: fixtureProject}
			approval := computerApproval{Nonce: strings.Repeat("a", 32), Scope: tc.scope, App: "Example"}
			if tc.bundle != "" {
				approval.Bundle = &tc.bundle
			}
			raw, _ := json.Marshal(approval)
			request := filepath.Join(dir, "approval-request-"+approval.Nonce+".json")
			response := filepath.Join(dir, "approval-response-"+approval.Nonce+".txt")
			stop, err := a.watch(t.Context(), dir)
			if err != nil {
				t.Fatal(err)
			}
			defer stop()
			if err = os.WriteFile(request+".tmp", raw, 0600); err != nil {
				t.Fatal(err)
			}
			if err = os.Rename(request+".tmp", request); err != nil {
				t.Fatal(err)
			}
			var card struct {
				RequestID string
				Options   []struct{ ID string }
			}
			select {
			case msg := <-sub.Messages:
				if msg.Event.Kind != "permission" || json.Unmarshal(msg.Event.Payload, &card) != nil || card.RequestID != "goddard-computer-use:"+base64.RawURLEncoding.EncodeToString(raw) {
					t.Fatal("incorrect permission")
				}
			case <-time.After(3 * time.Second):
				t.Fatal("missing approval")
			}
			if (len(card.Options) == 3) != (tc.bundle != "") || card.Options[0].ID != "task" || card.Options[len(card.Options)-1].ID != "deny" {
				t.Fatal(card.Options)
			}
			if hub.ResolveAgentPermission(fixtureID, fixtureID, card.RequestID, "task") {
				t.Fatal("wrong runtime")
			}
			b := &StableRuntimeBackend{Hub: hub}
			answer := func() error {
				_, err := b.handleStableResponse(t.Context(), &stableStopRoute{runtime: fixtureProject}, transport.Request{SessionID: fixtureID, Command: json.RawMessage(fmt.Sprintf(`{"type":"respond","requestId":%q,"optionId":%q}`, card.RequestID, tc.option))}, "respond")
				return err
			}
			switch tc.option {
			case "withdraw":
				if err = os.Remove(request); err != nil {
					t.Fatal(err)
				}
			case "cancel":
				stop()
			default:
				if err = answer(); err != nil {
					t.Fatal(err)
				}
			}
			select {
			case msg := <-sub.Messages:
				if msg.Event.Kind != "requestSettled" {
					t.Fatal(msg.Event.Kind)
				}
			case <-time.After(3 * time.Second):
				t.Fatal("stale permission")
			}
			if answer() == nil {
				t.Fatal("duplicate approval")
			}
			if tc.want == "" {
				stop()
				if _, err = os.Stat(response); !os.IsNotExist(err) {
					t.Fatal("unexpected decision")
				}
				return
			}
			deadline := time.Now().Add(3 * time.Second)
			for {
				data, err := os.ReadFile(response)
				if err == nil {
					if string(data) != tc.want {
						t.Fatalf("got %q", data)
					}
					break
				}
				if !os.IsNotExist(err) || time.Now().After(deadline) {
					t.Fatal(err)
				}
				time.Sleep(time.Millisecond)
			}
		})
	}
}

func TestComputerApprovalRejectsMismatchedIdentity(t *testing.T) {
	dir := t.TempDir()
	nonce := strings.Repeat("b", 32)
	name := "approval-request-" + nonce + ".json"
	bundle := "other"
	a := computerApproval{Nonce: "../escape", App: "Example", Scope: "app:org.example", Bundle: &bundle}
	if _, _, err := a.card(); err == nil {
		t.Fatal("mismatched app identity")
	}
	raw, _ := json.Marshal(a)
	if err := os.WriteFile(filepath.Join(dir, name), raw, 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := readApproval(dir, name); err == nil {
		t.Fatal("untrusted nonce")
	}
}
