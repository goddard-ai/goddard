package storage

import (
	"context"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentCreationAuthorityBoundaries(t *testing.T) {
	client := AgentChild{ClientRequest: true, Mode: "autoAcceptEdits"}
	if err := client.verifyRequest(context.Background(), nil); err != nil {
		t.Fatal(err)
	}
	if err := client.verifyRequest(runtimeipc.WithIngressAuthority(context.Background(), runtimeipc.IngressAuthority{}), nil); err == nil {
		t.Fatal("host ingress accepted as client")
	}
	client.Mode = "fullAccess"
	if err := client.verifyRequest(context.Background(), nil); err == nil {
		t.Fatal("senderless request elevated access")
	}
	scoped := AgentChild{Sender: liveTestID}
	if err := scoped.verifyRequest(context.Background(), nil); err == nil {
		t.Fatal("missing host grant accepted")
	}
}
