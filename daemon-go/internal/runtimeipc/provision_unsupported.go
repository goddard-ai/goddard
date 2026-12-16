//go:build !darwin && !linux

package runtimeipc

import (
	"context"
	"errors"
)

type AgentProvisioning struct {
	Descriptor string
	HelperDir  string
	Env        map[string]string
}

func PrepareAgentIngress(string, string, string, string, string, string) (AgentProvisioning, error) {
	return AgentProvisioning{}, errors.New("agent ingress provisioning is unavailable on this platform")
}
func ProvisionAgentIngress(context.Context, *Client, uint64, string, string, SessionRef, AgentProvisioning, []string, bool) error {
	return errors.New("agent ingress provisioning is unavailable on this platform")
}
func AgentEvidence(string, string, SessionRef, AgentProvisioning) (AgentIngressEvidence, error) {
	return AgentIngressEvidence{}, errors.New("agent ingress provisioning is unavailable on this platform")
}
func RetireAgentIngress(context.Context, *Client, uint64, string, string, AgentProvisioning, AgentIngressEvidence) error {
	return errors.New("agent ingress retirement is unavailable on this platform")
}
