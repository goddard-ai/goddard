//go:build darwin || linux

package runtimeipc

import (
	"bytes"
	"context"
	"crypto/sha1"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"syscall"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const agentGrantTTLMS = 30 * 24 * 60 * 60 * 1000
const maxIngressDescriptorBytes = 64 * 1024

type ingressDescriptor struct {
	Version uint32       `json:"version"`
	Root    string       `json:"root"`
	TaskID  string       `json:"taskId"`
	Grant   SessionGrant `json:"grant"`
}

// AgentProvisioning carries only non-secret provider launch paths and env.
type AgentProvisioning struct {
	Descriptor string
	HelperDir  string
	Env        map[string]string
}

func privateAgentDir(path string) error {
	if err := os.MkdirAll(path, 0700); err != nil {
		return err
	}
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || !info.IsDir() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 {
		return errors.New("agent directory is not private")
	}
	return nil
}

func hashAgentFile(path string) (string, error) {
	fd, err := syscall.Open(path, syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0)
	if err != nil {
		return "", err
	}
	f := os.NewFile(uintptr(fd), "agent helper")
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() {
		return "", errors.New("agent helper is not a regular file")
	}
	h := sha256.New()
	if _, err = io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// PrepareAgentIngress pins a content-addressed helper before admitting the
// session. Its environment contains paths and task identities, never a grant.
func PrepareAgentIngress(root, descriptorDir, helper, task, parent, reservation string) (AgentProvisioning, error) {
	var result AgentProvisioning
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return result, errors.New("invalid agent task")
	}
	for _, v := range []*string{&parent, &reservation} {
		if *v != "" {
			*v, err = wireuuid.Normalize(*v)
			if err != nil {
				return result, errors.New("invalid agent launch identity")
			}
		}
	}
	if _, err = ReadEndpoint(root); err != nil {
		return result, err
	}
	hash, err := hashAgentFile(helper)
	if err != nil {
		return result, err
	}
	if err = privateAgentDir(filepath.Join(root, "helpers")); err != nil {
		return result, err
	}
	dir := filepath.Join(root, "helpers", hash)
	if err = privateAgentDir(dir); err != nil {
		return result, err
	}
	destination := filepath.Join(dir, "goddard-agent")
	if got, e := hashAgentFile(destination); e == nil {
		if got != hash {
			return result, errors.New("pinned helper content mismatch")
		}
	} else if !errors.Is(e, os.ErrNotExist) {
		return result, e
	} else {
		input, e := os.Open(helper)
		if e != nil {
			return result, e
		}
		staged, e := os.CreateTemp(dir, "pin-*")
		if e != nil {
			input.Close()
			return result, e
		}
		temp := staged.Name()
		defer os.Remove(temp)
		if e = staged.Chmod(0500); e == nil {
			_, e = io.Copy(staged, input)
		}
		_ = input.Close()
		if e == nil {
			e = staged.Sync()
		}
		if closeErr := staged.Close(); e == nil {
			e = closeErr
		}
		if e != nil {
			return result, e
		}
		if got, e := hashAgentFile(temp); e != nil || got != hash {
			return result, errors.New("agent helper changed while pinning")
		}
		if e = os.Link(temp, destination); e != nil {
			if !errors.Is(e, os.ErrExist) {
				return result, e
			}
			if got, e := hashAgentFile(destination); e != nil || got != hash {
				return result, errors.New("pinned helper content mismatch")
			}
		}
		if d, e := os.Open(dir); e == nil {
			_ = d.Sync()
			_ = d.Close()
		}
	}
	if err = privateAgentDir(descriptorDir); err != nil {
		return result, err
	}
	result = AgentProvisioning{Descriptor: filepath.Join(descriptorDir, "ingress.json"), HelperDir: dir, Env: map[string]string{"GODDARD_RUNTIME_INGRESS": filepath.Join(descriptorDir, "ingress.json"), "GODDARD_TASK_ID": task}}
	if parent != "" {
		result.Env["GODDARD_PARENT_TASK_ID"] = parent
	}
	if reservation != "" {
		result.Env["GODDARD_RESOURCE_RESERVATION"] = reservation
	}
	return result, nil
}

func agentIngressClaimID(session SessionRef) (string, error) {
	id, err := wireuuid.Normalize(session.SessionID)
	if err != nil {
		return "", err
	}
	namespace, _ := hex.DecodeString("6ba7b8119dad11d180b400c04fd430c8")
	h := sha1.New()
	_, _ = h.Write(namespace)
	_, _ = fmt.Fprintf(h, "agent-ingress:%s:%d", id, session.Generation)
	digest := h.Sum(nil)[:16]
	digest[6] = (digest[6] & 0x0f) | 0x50
	digest[8] = (digest[8] & 0x3f) | 0x80
	return wireuuid.Normalize(hex.EncodeToString(digest))
}

func descriptorFields(raw []byte, names ...string) (map[string]json.RawMessage, error) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	first, err := decoder.Token()
	if err != nil || first != json.Delim('{') {
		return nil, errors.New("invalid descriptor object")
	}
	allowed := make(map[string]bool, len(names))
	for _, name := range names {
		allowed[name] = true
	}
	fields := make(map[string]json.RawMessage, len(names))
	for decoder.More() {
		token, err := decoder.Token()
		name, ok := token.(string)
		if err != nil || !ok || !allowed[name] {
			return nil, errors.New("invalid descriptor field")
		}
		if _, exists := fields[name]; exists {
			return nil, errors.New("duplicate descriptor field")
		}
		var value json.RawMessage
		if decoder.Decode(&value) != nil || bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
			return nil, errors.New("invalid descriptor field")
		}
		fields[name] = value
	}
	if _, err = decoder.Token(); err != nil || decoder.Decode(new(any)) != io.EOF || len(fields) != len(names) {
		return nil, errors.New("incomplete descriptor")
	}
	return fields, nil
}

func readAgentDescriptor(path string) (ingressDescriptor, error) {
	var descriptor ingressDescriptor
	fd, err := syscall.Open(path, syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0)
	if err != nil {
		return descriptor, errors.New("original ingress grant is unavailable; attachment blocked")
	}
	file := os.NewFile(uintptr(fd), "agent ingress descriptor")
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return descriptor, err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || !info.Mode().IsRegular() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 || info.Size() > maxIngressDescriptorBytes {
		return descriptor, errors.New("original ingress evidence is not a bounded private file")
	}
	raw, err := io.ReadAll(io.LimitReader(file, maxIngressDescriptorBytes+1))
	if err != nil || len(raw) > maxIngressDescriptorBytes {
		return descriptor, errors.New("invalid ingress evidence")
	}
	fields, err := descriptorFields(raw, "version", "root", "taskId", "grant")
	if err != nil {
		return descriptor, errors.New("original ingress grant is invalid; attachment blocked")
	}
	if _, err = descriptorFields(fields["grant"], "grantId", "sessionId", "generation", "token", "expiresAtMs"); err != nil {
		return descriptor, errors.New("original ingress grant is invalid; attachment blocked")
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&descriptor) != nil || decoder.Decode(new(any)) != io.EOF {
		return ingressDescriptor{}, errors.New("original ingress grant is invalid; attachment blocked")
	}
	if _, err = wireuuid.Normalize(descriptor.Grant.GrantID); err != nil || descriptor.Grant.Token == "" {
		return ingressDescriptor{}, errors.New("original ingress grant is invalid; attachment blocked")
	}
	return descriptor, nil
}

func writeAgentDescriptor(path string, descriptor ingressDescriptor) error {
	raw, err := json.Marshal(descriptor)
	if err != nil {
		return err
	}
	if len(raw) > maxIngressDescriptorBytes {
		return errors.New("ingress descriptor is oversized")
	}
	if err = privateAgentDir(filepath.Dir(path)); err != nil {
		return err
	}
	f, err := os.CreateTemp(filepath.Dir(path), ".ingress-*")
	if err != nil {
		return err
	}
	temp := f.Name()
	defer os.Remove(temp)
	if err = f.Chmod(0600); err == nil {
		_, err = f.Write(raw)
	}
	if err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	if err = os.Rename(temp, path); err != nil {
		return err
	}
	if dir, e := os.Open(filepath.Dir(path)); e == nil {
		_ = dir.Sync()
		_ = dir.Close()
	}
	return nil
}

func checkAgentGrant(ctx context.Context, root string, grant SessionGrant) error {
	endpoint, err := ReadEndpoint(root)
	if err != nil {
		return err
	}
	var dialer net.Dialer
	raw, err := dialer.DialContext(ctx, "unix", endpoint.Socket)
	if err != nil {
		return err
	}
	conn, ok := raw.(*net.UnixConn)
	if !ok {
		raw.Close()
		return errors.New("invalid runtime socket")
	}
	client := &Client{conn: conn}
	defer client.Close()
	same, err := sameUser(conn)
	if err != nil || !same {
		return errors.New("runtime socket peer is not the current user")
	}
	_, err = client.call(ctx, map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}, "ok")
	return err
}

// AgentEvidence reads claim identities and fingerprints the private grant.
// It does not replace host grant and claim verification during reattachment.
func AgentEvidence(root, task string, session SessionRef, prepared AgentProvisioning) (AgentIngressEvidence, error) {
	var evidence AgentIngressEvidence
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return evidence, err
	}
	session.SessionID, err = wireuuid.Normalize(session.SessionID)
	if err != nil {
		return evidence, err
	}
	descriptor, err := readAgentDescriptor(prepared.Descriptor)
	if err != nil {
		return evidence, err
	}
	descriptorTask, taskErr := wireuuid.Normalize(descriptor.TaskID)
	descriptorSession, sessionErr := wireuuid.Normalize(descriptor.Grant.SessionID)
	grantID, grantErr := wireuuid.Normalize(descriptor.Grant.GrantID)
	claimID, claimErr := agentIngressClaimID(session)
	if descriptor.Version != 1 || descriptor.Root != root || taskErr != nil || descriptorTask != task || sessionErr != nil || descriptorSession != session.SessionID || descriptor.Grant.Generation != session.Generation || grantErr != nil || claimErr != nil {
		return evidence, errors.New("agent ingress evidence scope mismatch")
	}
	grantBytes, err := json.Marshal(descriptor.Grant)
	if err != nil {
		return evidence, err
	}
	return AgentIngressEvidence{Session: session, ClaimID: claimID, GrantID: grantID, GrantFingerprint: sha256.Sum256(grantBytes)}, nil
}

// RetireAgentIngress reconciles a confirmed stopped generation before
// releasing its claim and removing its descriptor. The caller must have
// durably recorded the stop identity and expected evidence before dispatch.
// A lost release response is reconciled by inspecting inventory on retry.
func RetireAgentIngress(ctx context.Context, client *Client, epoch uint64, root, task string, prepared AgentProvisioning, expected AgentIngressEvidence) error {
	if client == nil || prepared.Descriptor == "" {
		return errors.New("agent retirement is not initialized")
	}
	inventory, err := client.Reconcile(ctx, epoch)
	if err != nil {
		return err
	}
	var value struct {
		Sessions []struct {
			Session SessionRef `json:"session"`
			Status  struct {
				State string `json:"state"`
			} `json:"status"`
			Claims []ResourceClaim `json:"claims"`
		} `json:"sessions"`
	}
	if json.Unmarshal(inventory, &value) != nil || value.Sessions == nil {
		return errors.New("invalid runtime inventory")
	}
	found := false
	claimPresent := false
	for _, session := range value.Sessions {
		if session.Session != expected.Session {
			continue
		}
		if found || session.Status.State != "terminated" || session.Claims == nil {
			return errors.New("agent runtime termination is not confirmed")
		}
		found = true
		for _, claim := range session.Claims {
			var detail struct {
				GrantID      string   `json:"grantId"`
				Reservations []string `json:"reservations"`
			}
			if claimPresent || claim.ClaimID != expected.ClaimID || claim.Session != expected.Session || json.Unmarshal(claim.Detail, &detail) != nil || detail.GrantID != expected.GrantID || !MatchesAgentReservations(expected, detail.Reservations) {
				return errors.New("agent ingress lease requires reconciliation")
			}
			claimPresent = true
		}
	}
	if !found {
		return errors.New("agent runtime termination is not confirmed")
	}
	_, statErr := os.Lstat(prepared.Descriptor)
	missing := errors.Is(statErr, os.ErrNotExist)
	if statErr != nil && !missing {
		return statErr
	}
	if !missing {
		evidence, e := AgentEvidence(root, task, expected.Session, prepared)
		evidence.ReservationFingerprint, evidence.ReservationCount = expected.ReservationFingerprint, expected.ReservationCount
		if e != nil || evidence != expected {
			return errors.New("agent descriptor changed before retirement")
		}
	} else if claimPresent {
		return errors.New("agent descriptor is missing while its claim remains")
	}
	if claimPresent {
		if err = client.ReleaseClaim(ctx, epoch, expected.ClaimID); err != nil {
			return err
		}
	}
	if !missing {
		if _, err = client.Reconcile(ctx, epoch); err != nil {
			return err
		}
		evidence, e := AgentEvidence(root, task, expected.Session, prepared)
		evidence.ReservationFingerprint, evidence.ReservationCount = expected.ReservationFingerprint, expected.ReservationCount
		if e != nil || evidence != expected {
			return errors.New("agent descriptor changed before retirement")
		}
		if err = os.Remove(prepared.Descriptor); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		if dir, e := os.Open(filepath.Dir(prepared.Descriptor)); e == nil {
			_ = dir.Sync()
			_ = dir.Close()
		}
	}
	return nil
}

// ProvisionAgentIngress issues a fresh grant after admission or restores the
// original grant on reattachment. Ambiguous failures leave evidence in place;
// callers must reconcile before retrying or releasing any lease.
func ProvisionAgentIngress(ctx context.Context, client *Client, epoch uint64, root, task string, session SessionRef, prepared AgentProvisioning, reservations []string, reattaching bool) error {
	return provisionAgentIngress(ctx, client, epoch, root, task, session, prepared, reservations, reattaching, false)
}

// verifiedAgentPeerPID takes the same stream lease used by authenticated RPCs.
// Checking the peer's kernel-reported PID prevents an endpoint record from
// redirecting reservations to a different live process.
func (c *Client) verifiedAgentPeerPID(ctx context.Context) (uint32, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		return 0, errors.New("runtime connection is closed")
	}
	if err := ctx.Err(); err != nil {
		return 0, err
	}
	if c.owner != nil {
		stream, release, err := c.owner.leaseTaskStream(ctx)
		if err != nil {
			return 0, err
		}
		defer release()
		return stream.verifiedAgentPeerPID(ctx)
	}
	if c.conn == nil {
		return 0, errors.New("runtime connection is unavailable")
	}
	return peerPID(c.conn)
}

func verifyAgentPeer(ctx context.Context, client *Client, endpoint Endpoint) error {
	pid, err := client.verifiedAgentPeerPID(ctx)
	if err != nil {
		return err
	}
	if pid != endpoint.PID {
		return errors.New("runtime endpoint process does not match connected peer")
	}
	return nil
}

// VerifyResourceAnchor ties a process identity to an authenticated runtime
// stream and live session before it can own future broker reservations.
func VerifyResourceAnchor(ctx context.Context, client *Client, epoch uint64, instance string, session SessionRef, pid uint32) (resourcebroker.AnchorIdentity, error) {
	var empty resourcebroker.AnchorIdentity
	if client == nil {
		return empty, errors.New("runtime connection is unavailable")
	}
	normalized, err := wireuuid.Normalize(instance)
	if err != nil || normalized != instance {
		return empty, errors.New("invalid runtime instance")
	}
	observed, err := client.verifiedAgentPeerPID(ctx)
	if err != nil {
		return empty, err
	}
	if observed != pid {
		return empty, errors.New("resource anchor does not match connected runtime peer")
	}
	anchor, err := resourcebroker.CaptureAnchorIdentity(pid)
	if err != nil {
		return empty, err
	}
	inventory, err := client.Reconcile(ctx, epoch)
	if err != nil {
		return empty, err
	}
	if !hasLiveAgentSession(inventory, instance, session) {
		return empty, errors.New("resource anchor runtime requires reconciliation")
	}
	observed, err = client.verifiedAgentPeerPID(ctx)
	if err != nil {
		return empty, err
	}
	if observed != pid {
		return empty, errors.New("runtime peer changed during resource binding")
	}
	current, err := resourcebroker.CaptureAnchorIdentity(pid)
	if err != nil {
		return empty, err
	}
	if current != anchor {
		return empty, errors.New("runtime process changed during resource binding")
	}
	return anchor, nil
}

// ProvisionReconciledAgentIngress reanchors the task's live unscoped broker
// claims before publishing them in the host lease. An error may follow broker
// changes or host contact; the caller must reconcile before another attempt.
// On reattachment the original descriptor, grant and host claim must match.
// The caller must hold the task lifecycle gate and verify the task-to-session
// link; the host session inventory does not itself identify the task.
func ProvisionReconciledAgentIngress(ctx context.Context, client *Client, epoch uint64, root, task string, session SessionRef, prepared AgentProvisioning, broker *resourcebroker.Broker, reattaching bool) ([]string, error) {
	if client == nil || broker == nil || root == "" || prepared.Descriptor == "" || prepared.HelperDir == "" {
		return nil, errors.New("agent provisioning is not initialized")
	}
	var err error
	task, err = wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	session.SessionID, err = wireuuid.Normalize(session.SessionID)
	if err != nil {
		return nil, err
	}
	endpoint, err := ReadEndpoint(root)
	if err != nil {
		return nil, err
	}
	inventory, err := client.Reconcile(ctx, epoch)
	if err != nil {
		return nil, err
	}
	if !hasLiveAgentSession(inventory, endpoint.Instance, session) {
		return nil, errors.New("agent runtime session requires reconciliation")
	}
	if err = verifyAgentPeer(ctx, client, endpoint); err != nil {
		return nil, err
	}
	if reattaching {
		descriptor, e := readAgentDescriptor(prepared.Descriptor)
		if e != nil {
			return nil, e
		}
		descriptorTask, taskErr := wireuuid.Normalize(descriptor.TaskID)
		descriptorSession, sessionErr := wireuuid.Normalize(descriptor.Grant.SessionID)
		if descriptor.Version != 1 || descriptor.Root != root || taskErr != nil || descriptorTask != task || sessionErr != nil || descriptorSession != session.SessionID || descriptor.Grant.Generation != session.Generation {
			return nil, errors.New("original ingress grant scope disagrees with attachment")
		}
		claimID, e := agentIngressClaimID(session)
		if e != nil {
			return nil, e
		}
		if !hasOriginalAgentClaim(inventory, session, claimID, descriptor.Grant.GrantID) {
			return nil, errors.New("original ingress lease evidence is missing or disagrees with the descriptor")
		}
		if e = checkAgentGrant(ctx, root, descriptor.Grant); e != nil {
			return nil, errors.New("original ingress authority expired or was revoked; attachment blocked")
		}
	}
	anchor, err := resourcebroker.CaptureAnchorIdentity(endpoint.PID)
	if err != nil {
		return nil, err
	}
	// The start stamp is meaningful only if this is still the authenticated
	// live host whose socket supplied the PID.
	if err = verifyAgentPeer(ctx, client, endpoint); err != nil {
		return nil, err
	}
	inventory, err = client.Reconcile(ctx, epoch)
	if err != nil {
		return nil, err
	}
	if !hasLiveAgentSession(inventory, endpoint.Instance, session) {
		return nil, errors.New("agent runtime session changed before reservation handoff")
	}
	ids, err := broker.ReanchorTaskClaimsVerified(task, anchor)
	if err != nil {
		return ids, err
	}
	current, err := ReadEndpoint(root)
	if err != nil {
		return ids, err
	}
	if current.Instance != endpoint.Instance || current.Namespace != endpoint.Namespace || current.Socket != endpoint.Socket || current.PID != endpoint.PID {
		return ids, errors.New("runtime endpoint changed during reservation handoff")
	}
	if err = verifyAgentPeer(ctx, client, current); err != nil {
		return ids, err
	}
	inventory, err = client.Reconcile(ctx, epoch)
	if err != nil {
		return ids, err
	}
	if !hasLiveAgentSession(inventory, endpoint.Instance, session) {
		return ids, errors.New("agent runtime session changed during reservation handoff")
	}
	if err = provisionAgentIngress(ctx, client, epoch, root, task, session, prepared, ids, reattaching, true); err != nil {
		return ids, err
	}
	return ids, nil
}

func hasLiveAgentSession(inventory json.RawMessage, instance string, session SessionRef) bool {
	var value struct {
		RuntimeInstance string `json:"runtimeInstance"`
		Sessions        []struct {
			Session SessionRef `json:"session"`
			Status  struct {
				State string `json:"state"`
			} `json:"status"`
		} `json:"sessions"`
	}
	if json.Unmarshal(inventory, &value) != nil || value.Sessions == nil {
		return false
	}
	id, err := wireuuid.Normalize(value.RuntimeInstance)
	if err != nil || id != instance {
		return false
	}
	count := 0
	for _, item := range value.Sessions {
		if item.Session == session {
			if item.Status.State != "live" {
				return false
			}
			count++
		}
	}
	return count == 1
}

func hasOriginalAgentClaim(inventory json.RawMessage, session SessionRef, claimID, grantID string) bool {
	var value struct {
		Sessions []struct {
			Session SessionRef      `json:"session"`
			Claims  []ResourceClaim `json:"claims"`
		} `json:"sessions"`
	}
	if json.Unmarshal(inventory, &value) != nil || value.Sessions == nil {
		return false
	}
	count := 0
	sessionCount := 0
	for _, item := range value.Sessions {
		if item.Session != session {
			continue
		}
		sessionCount++
		for _, claim := range item.Claims {
			if claim.ClaimID != claimID {
				continue
			}
			var detail struct {
				GrantID      string   `json:"grantId"`
				Reservations []string `json:"reservations"`
			}
			if claim.Session != session || json.Unmarshal(claim.Detail, &detail) != nil || detail.GrantID != grantID || detail.Reservations == nil {
				return false
			}
			seen := map[string]bool{}
			for _, id := range detail.Reservations {
				normalized, err := wireuuid.Normalize(id)
				if err != nil || seen[normalized] {
					return false
				}
				seen[normalized] = true
			}
			count++
		}
	}
	return sessionCount == 1 && count == 1
}

func provisionAgentIngress(ctx context.Context, client *Client, epoch uint64, root, task string, session SessionRef, prepared AgentProvisioning, reservations []string, reattaching, reconciled bool) error {
	if client == nil || prepared.Descriptor == "" || prepared.HelperDir == "" {
		return errors.New("agent provisioning is not initialized")
	}
	// Reservation ownership must be reconciled against the host-wide broker
	// before it can be represented in a runtime claim. The Go broker does not
	// yet provide that authority, so do not issue a grant or write evidence.
	if len(reservations) != 0 && !reconciled {
		return errors.New("agent reservation ownership requires broker reconciliation")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	session.SessionID, err = wireuuid.Normalize(session.SessionID)
	if err != nil {
		return err
	}
	claimID, err := agentIngressClaimID(session)
	if err != nil {
		return err
	}
	anchored := make([]string, 0, len(reservations))
	for _, r := range reservations {
		id, e := wireuuid.Normalize(r)
		if e != nil {
			return e
		}
		anchored = append(anchored, id)
	}
	var grant SessionGrant
	if reattaching {
		descriptor, e := readAgentDescriptor(prepared.Descriptor)
		if e != nil {
			return e
		}
		taskID, taskErr := wireuuid.Normalize(descriptor.TaskID)
		sessionID, sessionErr := wireuuid.Normalize(descriptor.Grant.SessionID)
		if descriptor.Version != 1 || descriptor.Root != root || taskErr != nil || taskID != task || sessionErr != nil || sessionID != session.SessionID || descriptor.Grant.Generation != session.Generation {
			return errors.New("original ingress grant scope disagrees with attachment")
		}
		inventory, e := client.Reconcile(ctx, epoch)
		if e != nil {
			return e
		}
		var value struct {
			Sessions []struct {
				Session SessionRef      `json:"session"`
				Claims  []ResourceClaim `json:"claims"`
			} `json:"sessions"`
		}
		if json.Unmarshal(inventory, &value) != nil {
			return errors.New("invalid runtime inventory")
		}
		found := false
		if reconciled {
			found = hasOriginalAgentClaim(inventory, session, claimID, descriptor.Grant.GrantID)
		}
		for _, item := range value.Sessions {
			if item.Session == session {
				for _, claim := range item.Claims {
					if claim.ClaimID == claimID {
						var detail struct {
							GrantID      string   `json:"grantId"`
							Reservations []string `json:"reservations"`
						}
						if !reconciled && json.Unmarshal(claim.Detail, &detail) == nil && detail.GrantID == descriptor.Grant.GrantID && detail.Reservations != nil && equalAgentReservations(detail.Reservations, anchored) {
							found = true
						}
					}
				}
			}
		}
		if !found {
			return errors.New("original ingress lease evidence is missing or disagrees with the descriptor")
		}
		if e = checkAgentGrant(ctx, root, descriptor.Grant); e != nil {
			return errors.New("original ingress authority expired or was revoked; attachment blocked")
		}
		grant = descriptor.Grant
	} else {
		grant, err = client.IssueGrant(ctx, epoch, session, agentGrantTTLMS)
		if err != nil {
			return err
		}
	}
	if err = writeAgentDescriptor(prepared.Descriptor, ingressDescriptor{Version: 1, Root: root, TaskID: task, Grant: grant}); err != nil {
		return err
	}
	detail, err := json.Marshal(map[string]any{"descriptor": prepared.Descriptor, "helperDir": prepared.HelperDir, "grantId": grant.GrantID, "reservations": anchored})
	if err != nil {
		return err
	}
	return client.RegisterClaim(ctx, epoch, ResourceClaim{ClaimID: claimID, Session: session, Resources: []string{"agent-ingress", "cli-helper"}, Detail: detail})
}

func equalAgentReservations(existing, anchored []string) bool {
	if len(existing) != len(anchored) {
		return false
	}
	for i, id := range existing {
		normalized, err := wireuuid.Normalize(id)
		if err != nil || normalized != anchored[i] {
			return false
		}
	}
	return true
}
