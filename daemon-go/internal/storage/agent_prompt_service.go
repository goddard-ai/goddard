package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// ErrAgentPromptDenied identifies an authorization refusal without exposing details.
var ErrAgentPromptDenied = errors.New("agent prompt is not authorized")

// ErrAgentPromptScheduleUnavailable leaves a committed request pending for retry.
var ErrAgentPromptScheduleUnavailable = errors.New("agent prompt target is not ready")

// ErrAgentPromptAuthorityBusy leaves the host request pending for a fresh
// authority observation instead of blocking while holding the controller.
var ErrAgentPromptAuthorityBusy = errors.New("agent prompt authority is busy")

var errAgentPromptSteerRequired = errors.New("agent prompt requires steering")
var errAgentPromptSteerRecovery = errors.New("agent steer receipt requires its own recovery path")
var errAgentPromptBossRecovery = errors.New("Boss prompt receipt requires its own recovery path")

// Rust defaults an omitted delivery field to interrupt.
func agentPromptDelivery(fields map[string]json.RawMessage) (string, bool) {
	raw, exists := fields["delivery"]
	if !exists {
		return "interrupt", true
	}
	var delivery string
	if json.Unmarshal(raw, &delivery) != nil || (delivery != "queue" && delivery != "interrupt" && delivery != "steer") {
		return "", false
	}
	return delivery, true
}

// ExperimentalAgentPromptIngressConfig requires transaction-local Boss and
// task authorization and a nonblocking target publication and wake.
// Steer publication is optional and requires a host-advertised capability;
// scheduling must defer any provider startup until outside the controller.
type ExperimentalAgentPromptIngressConfig struct {
	Settings  AgentPromptSettings
	Authorize AgentPromptAuthorizer // populated on a scoped worker copy
	// AcquireAuthority must not wait for another owner or call a controller:
	// the ingress controller is already held. Its lease must serialize every
	// relevant Boss journal and continuity mutation through admission.
	AcquireAuthority func(context.Context) (AgentPromptAuthorizer, func(), error)
	// CheckTarget applies only to new admissions, after checking durable receipts.
	CheckTarget  func(string) error
	Schedule     func(task, source, requestID string) error
	PublishSteer func(string, string, string, string, json.RawMessage) error
	ReleaseSteer func(string, string, string)
}

// AgentPromptAuthorizer reads authority inside the admission transaction. The
// corresponding lease must remain held until the handler returns. An empty
// target requests sender-only authorization before looking up a thread.
// Admission always requires a second check with the resolved recipient.
type AgentPromptAuthorizer func(context.Context, *sql.Conn, string, string, runtimeipc.ForwardedRequest) error

func isAgentPromptIngress(request runtimeipc.ForwardedRequest) bool {
	var command struct {
		Type string `json:"type"`
	}
	return json.Unmarshal(request.Subject, &command) == nil && command.Type == "agentPrompt"
}

// ConfigureExperimentalAgentPromptIngress installs one policy before any
// ingress service starts. The owning daemon must provide all missing behavior.
func (m *StableRuntimeManager) ConfigureExperimentalAgentPromptIngress(config *ExperimentalAgentPromptIngressConfig) error {
	if m == nil || m.live == nil || config == nil || config.Settings == nil || config.AcquireAuthority == nil || config.Schedule == nil || (config.PublishSteer != nil && config.ReleaseSteer == nil) {
		return errors.New("agent prompt ingress policy is unavailable")
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.agentPromptIngress != nil || len(m.ingressServices) != 0 {
		return errors.New("agent prompt ingress policy is already active")
	}
	copy := *config
	m.agentPromptIngress = &copy
	return nil
}

// Called only under controller.WithIngressControl. An unavailable route or
// busy policy leaves the request forwarded for retry. No generic ingress
// receipt may be created for this specialized operation.
func (m *StableRuntimeManager) handleAgentPromptIngress(ctx context.Context, config *ExperimentalAgentPromptIngressConfig, controller *runtimeipc.SharedController, service *runtimeipc.Client, source string, request runtimeipc.ForwardedRequest) error {
	epoch := controller.Grant().Epoch
	observed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil {
		return err
	}
	if observed == nil || !observed.Forwarded || observed.Request.RequestID != request.RequestID || observed.Request.Session != request.Session || observed.Request.GrantID != request.GrantID || observed.Request.Class != request.Class || observed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(observed.Request.Subject, request.Subject) {
		return nil
	}
	fields, err := strictFields(request.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	var kind, prompt string
	if err == nil {
		err = errors.Join(json.Unmarshal(fields["type"], &kind), json.Unmarshal(fields["prompt"], &prompt))
	}
	_, deliveryValid := agentPromptDelivery(fields)
	selector, valid := promptSelector(fields)
	if err != nil || kind != "agentPrompt" || !deliveryValid || strings.TrimSpace(prompt) == "" || !valid {
		_, err = service.ServiceResult(ctx, epoch, request.RequestID, ingressOutcome("failed", "this agent prompt form requires reconciliation"))
		return err
	}
	if config.AcquireAuthority == nil {
		return errors.New("agent prompt authority lease is unavailable")
	}
	authorize, release, err := config.AcquireAuthority(ctx)
	if err != nil {
		if release != nil {
			release()
		}
		if errors.Is(err, ErrAgentPromptAuthorityBusy) {
			return nil
		}
		return err
	}
	if release == nil {
		return errors.New("agent prompt authority release is unavailable")
	}
	defer release()
	if authorize == nil {
		return errors.New("agent prompt authorizer is unavailable")
	}
	target, err := m.live.resolvePromptTarget(ctx, source, request, selector, func() error {
		now := uint64(time.Now().UnixMilli())
		if observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || *observed.GrantExpiresAtMS <= now || request.DeadlineMS <= now {
			return ErrAgentPromptDenied
		}
		return config.Settings.withAgentPromptTools(func() error {
			conn, err := m.live.db.Conn(ctx)
			if err != nil {
				return err
			}
			defer conn.Close()
			if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
				return err
			}
			defer conn.ExecContext(context.Background(), "ROLLBACK")
			return authorize(ctx, conn, source, "", request)
		})
	})
	if err != nil {
		var refusal agentThreadError
		switch {
		case errors.Is(err, errAgentPromptGateBusy), errors.Is(err, ErrAgentPromptAuthorityBusy), errors.Is(err, ErrSessionWriteConflict):
			return nil
		case errors.Is(err, errAgentPromptToolsDisabled), errors.Is(err, ErrAgentPromptDenied):
			refusal = "agent prompt is not authorized"
		case !errors.As(err, &refusal):
			return err
		}
		_, err = service.ServiceResult(ctx, epoch, request.RequestID, ingressOutcome("failed", refusal.Error()))
		return err
	}
	scopedConfig := *config
	scopedConfig.Authorize = authorize
	var reportErr error
	err = m.serveAgentPromptUnderControl(ctx, config.Settings, controller, service, source, target, request, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn) error {
		return authorize(ctx, conn, source, target, request)
	}, config.CheckTarget, func(task string) error { return config.Schedule(task, source, request.RequestID) }, func(outcome json.RawMessage) error {
		_, reportErr = service.ServiceResult(ctx, epoch, request.RequestID, outcome)
		return reportErr
	})
	if reportErr != nil {
		return reportErr
	}
	if (errors.Is(err, errAgentPromptSteerRequired) || errors.Is(err, errAgentPromptSteerRecovery)) && config.PublishSteer != nil && service.SupportsCapability("agent-steer-v1") {
		err = m.withAgentSteerCompatibilityFenceUnderControl(ctx, controller, func(advance agentSteerFenceAdvance) error {
			return m.serveAgentSteerUnderControl(ctx, &scopedConfig, controller, service, source, target, request, advance)
		})
		if err == nil {
			return nil
		}
	}
	if errors.Is(err, errAgentPromptToolsDisabled) || errors.Is(err, ErrAgentPromptDenied) {
		_, err = service.ServiceResult(ctx, epoch, request.RequestID, ingressOutcome("failed", "agent prompt is not authorized"))
		return err
	}
	if errors.Is(err, errAgentPromptSteerRequired) {
		_, err = service.ServiceResult(ctx, epoch, request.RequestID, ingressOutcome("failed", "agent prompt steering requires reconciliation"))
		return err
	}
	if errors.Is(err, errAgentPromptIngressUncertain) {
		_, err = service.ServiceResult(ctx, epoch, request.RequestID, ingressOutcome("uncertain", "agent prompt admission requires reconciliation"))
		return err
	}
	if errors.Is(err, errAgentPromptGateBusy) || errors.Is(err, ErrAgentPromptAuthorityBusy) || errors.Is(err, ErrAgentPromptScheduleUnavailable) || errors.Is(err, runtimeipc.ErrCommandBusy) {
		return nil
	}
	if errors.Is(err, errAgentPromptSteerRecovery) || errors.Is(err, errAgentPromptBossRecovery) {
		return nil
	}
	return err
}

// serveAgentPromptUnderControl is the receipt-backed queue admission boundary.
// The caller holds the source host controller gate, resolves the target, and
// supplies current Boss/target authority. schedule must be a nonblocking wake:
// it runs under a SQLite write reservation and must not start a runtime or
// acquire another controller. A failed wake leaves the receipt for retry.
func (m *StableRuntimeManager) serveAgentPromptUnderControl(ctx context.Context, settings AgentPromptSettings, controller agentPromptController, inspector agentPromptInspector, source, target string, request runtimeipc.ForwardedRequest, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error, checkTarget, schedule func(string) error, report func(json.RawMessage) error) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || inspector == nil || settings == nil || nowMS == nil || authorize == nil || schedule == nil || report == nil {
		return errors.New("agent prompt service is unavailable")
	}
	fields, err := strictFields(request.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	if err != nil {
		return errors.New("invalid agent prompt request")
	}
	var kind string
	_, deliveryValid := agentPromptDelivery(fields)
	if json.Unmarshal(fields["type"], &kind) != nil || kind != "agentPrompt" || !matchesPromptTarget(fields, target) || !deliveryValid {
		return errors.New("invalid agent prompt target")
	}
	epoch := controller.Grant().Epoch
	namespace, instance := controller.Identity()
	observed, err := inspector.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil {
		return err
	}
	if observed == nil || observed.Request.RequestID != request.RequestID || observed.Request.Session != request.Session || observed.Request.GrantID != request.GrantID || observed.Request.Class != request.Class || observed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(observed.Request.Subject, request.Subject) || !observed.Forwarded {
		return errors.New("agent prompt host evidence changed")
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return errors.New("agent prompt host request is no longer forwarded")
	}
	reportExisting := func() (bool, error) {
		conn, err := m.live.db.Conn(ctx)
		if err != nil {
			return false, err
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return false, err
		}
		defer conn.ExecContext(context.Background(), "ROLLBACK")
		marked, err := bossPromptReceiptMarked(ctx, conn, request.RequestID)
		if err != nil {
			return false, err
		}
		if marked {
			return true, errAgentPromptBossRecovery
		}
		outcome, found, err := readStableAgentPromptReceipt(ctx, conn, source, request.Session, request, namespace, instance)
		if err != nil || !found {
			return found, err
		}
		var steerTable, steer bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&steerTable); err != nil {
			return true, err
		}
		if steerTable {
			if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents WHERE request_id=?)`, request.RequestID).Scan(&steer); err != nil {
				return true, err
			}
			if steer {
				return true, errAgentPromptSteerRecovery
			}
		}
		var value struct {
			Outcome string `json:"outcome"`
			Result  struct {
				Type string `json:"type"`
			} `json:"result"`
		}
		if json.Unmarshal(outcome, &value) != nil {
			return true, errors.New("invalid agent prompt receipt")
		}
		if value.Outcome == "completed" && value.Result.Type == "ack" {
			var admitted string
			if err = conn.QueryRowContext(ctx, `SELECT target_task FROM go_stable_agent_prompt_admissions WHERE request_id=?`, request.RequestID).Scan(&admitted); err != nil {
				return true, err
			}
			if admitted != target {
				return true, errAgentPromptIngressUncertain
			}
			if err = schedule(target); err != nil {
				return true, err
			}
		}
		return true, report(outcome)
	}
	found, err := reportExisting()
	if err != nil || found {
		return err
	}
	if checkTarget != nil {
		if err := checkTarget(target); err != nil {
			return err
		}
	}
	if _, err = m.commitAuthorizedAgentPromptQueueUnderControl(ctx, settings, controller, inspector, source, target, request, nowMS, authorize); err != nil {
		return err
	}
	found, err = reportExisting()
	if err != nil {
		return err
	}
	if !found {
		return errors.New("committed agent prompt receipt is unavailable")
	}
	return nil
}
