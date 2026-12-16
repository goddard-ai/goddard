package runtimeipc

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SessionGrant is a scoped bearer credential. Its token must never be logged
// or exposed in readiness output; store the complete grant only in a private
// descriptor owned by the session.
type SessionGrant struct {
	GrantID     string `json:"grantId"`
	SessionID   string `json:"sessionId"`
	Generation  uint64 `json:"generation"`
	Token       string `json:"token"`
	ExpiresAtMS uint64 `json:"expiresAtMs"`
}

// String and GoString avoid accidental bearer disclosure in formatted logs.
func (SessionGrant) String() string   { return "runtime session grant [redacted]" }
func (SessionGrant) GoString() string { return "runtime session grant [redacted]" }

// ResourceClaim is durable host-owned lease evidence. Detail may contain
// sensitive data and callers must not log the claim.
type ResourceClaim struct {
	ClaimID   string          `json:"claimId"`
	Session   SessionRef      `json:"session"`
	Resources []string        `json:"resources"`
	Detail    json.RawMessage `json:"detail"`
}

// AgentIngressEvidence contains the claim identities and a grant fingerprint
// used to detect descriptor replacement while attaching. Do not log it.
type AgentIngressEvidence struct {
	Session                SessionRef
	ClaimID                string
	GrantID                string
	GrantFingerprint       [32]byte
	ReservationFingerprint [32]byte
	ReservationCount       uint64
}

// WithReconciledAgentReservations binds already broker-verified identities to
// the grant evidence. Callers must not pass unverified host-provided IDs.
func WithReconciledAgentReservations(evidence AgentIngressEvidence, ids []string) (AgentIngressEvidence, error) {
	if ids == nil {
		return evidence, errors.New("missing agent reservation evidence")
	}
	if len(ids) == 0 {
		evidence.ReservationFingerprint, evidence.ReservationCount = [32]byte{}, 0
		return evidence, nil
	}
	seen := make(map[string]bool, len(ids))
	hash := sha256.New()
	for _, raw := range ids {
		id, err := wireuuid.Normalize(raw)
		if err != nil || seen[id] {
			return evidence, errors.New("invalid agent reservation evidence")
		}
		seen[id] = true
		_, _ = hash.Write([]byte(id))
	}
	copy(evidence.ReservationFingerprint[:], hash.Sum(nil))
	evidence.ReservationCount = uint64(len(ids))
	return evidence, nil
}

// MatchesAgentReservations compares host claim identities with verified grant
// evidence, rejecting malformed or duplicate IDs.
func MatchesAgentReservations(evidence AgentIngressEvidence, ids []string) bool {
	actual, err := WithReconciledAgentReservations(AgentIngressEvidence{}, ids)
	return err == nil && actual.ReservationCount == evidence.ReservationCount && actual.ReservationFingerprint == evidence.ReservationFingerprint
}

// IssueGrant creates a new scoped credential. An I/O failure may follow a
// durable grant issuance; callers must not infer that no credential exists.
func (c *Client) IssueGrant(ctx context.Context, epoch uint64, session SessionRef, ttlMS uint64) (SessionGrant, error) {
	raw, err := c.call(ctx, map[string]any{"op": "issueGrant", "epoch": epoch, "session": session, "ttlMs": ttlMS}, "grant")
	if err != nil {
		return SessionGrant{}, err
	}
	var response struct {
		Grant *struct {
			GrantID     *string `json:"grantId"`
			SessionID   *string `json:"sessionId"`
			Generation  *uint64 `json:"generation"`
			Token       *string `json:"token"`
			ExpiresAtMS *uint64 `json:"expiresAtMs"`
		} `json:"grant"`
	}
	if json.Unmarshal(raw, &response) == nil && response.Grant != nil {
		g := response.Grant
		if g.GrantID != nil && g.SessionID != nil && g.Generation != nil && g.Token != nil && *g.Token != "" && g.ExpiresAtMS != nil {
			_, grantErr := wireuuid.Normalize(*g.GrantID)
			actual, actualErr := wireuuid.Normalize(*g.SessionID)
			expected, expectedErr := wireuuid.Normalize(session.SessionID)
			if grantErr == nil && actualErr == nil && expectedErr == nil && actual == expected && *g.Generation == session.Generation {
				return SessionGrant{GrantID: *g.GrantID, SessionID: *g.SessionID, Generation: *g.Generation, Token: *g.Token, ExpiresAtMS: *g.ExpiresAtMS}, nil
			}
		}
	}
	_ = c.Close()
	return SessionGrant{}, errors.New("invalid runtime session grant")
}

// RegisterClaim records lease ownership. A transport failure is ambiguous;
// reconcile the host inventory before deciding whether to retry or release.
func (c *Client) RegisterClaim(ctx context.Context, epoch uint64, claim ResourceClaim) error {
	_, err := c.call(ctx, map[string]any{"op": "registerClaim", "epoch": epoch, "claim": claim}, "ok")
	return err
}

// ReleaseClaim is explicit and epoch-fenced; detachment alone never releases.
func (c *Client) ReleaseClaim(ctx context.Context, epoch uint64, claimID string) error {
	_, err := c.call(ctx, map[string]any{"op": "releaseClaim", "epoch": epoch, "claimId": claimID}, "ok")
	return err
}
