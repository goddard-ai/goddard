package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BossViewBackend serves Boss views for human and scoped callers. Activate must make the Boss
// service active, including waking the queue and chains on first activation.
// Snapshot returns the service's current detached document after activation.
type BossViewBackend struct {
	CounselRecommendation func(context.Context, string, map[string]json.RawMessage) (json.RawMessage, error)
	Deliverable           func(context.Context, string, boss.DeliverableOperation) (any, error)
	FinalizePlan          func(context.Context, map[string]json.RawMessage) (any, error)
	CreatePlan            func(context.Context, string, boss.PlanRequest) (any, any, error)
	InstructionPins       func(context.Context, string, json.RawMessage) (any, error)
	PersonaDefaults       func(context.Context, string) (any, error)
	ReportBlocker         func(context.Context, string, string) error
	EditRoster            func(context.Context, string, map[string]json.RawMessage) (json.RawMessage, error)
	FileOperation         func(ctx context.Context, caller, kind, name, content string) (any, error)
	SetResourcePolicy     func(context.Context, string, json.RawMessage) (json.RawMessage, error)
	HandoffSessions       *storage.LiveSessions
	Roster                func(context.Context, string) (string, error)
	// Resources reads status unless given a validated reservation to clear.
	Resources                  func(clearID string) (any, error)
	Hub                        *transport.Hub
	WithBossState              func(context.Context, string, string, func(json.RawMessage) error) error
	History                    *AgentHistoryBackend
	ReadSettings               func() ([]byte, error)
	Enabled                    func(context.Context) bool
	Activate                   func(context.Context) error
	Snapshot                   func(context.Context) (json.RawMessage, error)
	Context                    func(context.Context, string) (string, error)
	WriteAutomation            func(context.Context, string, string, string, json.RawMessage) (AutomationDocument, error)
	ListAutomations            func(context.Context, string) (AutomationDocument, error)
	ConfigureProjectSubmission func(context.Context, string, string, *bool, *string) error
	ListProjects               func(context.Context, string) ([]CanonicalBossProject, error)
	OpenCounsel                func(context.Context, string, *string, string) (any, any, error)
	Open                       func(context.Context, string, *string, string) (any, any, error)
	// FenceCaller checks the scoped runtime against retired Boss generations.
	FenceCaller func(context.Context, string) error
	Fallback    transport.RequestBackend
}

func (b *BossViewBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err = json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	// The same gate must cover operations delegated to the control and
	// summon backends, including the separate desktop composer command.
	if (kind == "boss" || kind == "employeeComposerPrompt") && (b.Enabled == nil || !b.Enabled(ctx)) {
		return nil, errors.New("Boss is disabled by the experiment setting")
	}
	if kind != "boss" {
		return b.forward(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	operation, err := commandFields(fields["operation"], false)
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(operation["type"], &kind); err != nil {
		return nil, err
	}
	switch kind {
	case "counsel":
		return b.handleCounsel(ctx, agent, fields["operation"])
	case "publishDeliverable", "dismissDeliverable", "pinDeliverable", "sweepDeliverable", "archiveDeliverable", "markDeliverableViewed":
		if b.Deliverable == nil {
			return nil, errors.New("Boss deliverables are unavailable")
		}
		op, err := parseDeliverable(kind, fields["operation"])
		if err != nil {
			return nil, err
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		return bossOperationResult(b.Deliverable(ctx, agent, op))
	case "finalizePlan":
		if agent != "" {
			return nil, errors.New("plan finalization is user-only — use the approve control in the app")
		}
		if b.FinalizePlan == nil {
			return nil, errors.New("plan approval is unavailable")
		}
		op, err := bossOperationFields(fields["operation"], "type", "planFile", "items", "reviewed")
		if err != nil {
			return nil, err
		}
		if review := op["reviewed"]; review != nil && string(review) != "null" {
			if _, err = bossOperationFields(review, "ownerId", "planId", "contentDigest"); err != nil {
				return nil, err
			}
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		return bossOperationResult(b.FinalizePlan(ctx, op))
	case "createPlan":
		if b.CreatePlan == nil {
			return nil, errors.New("planning sessions are unavailable")
		}
		if _, err = bossOperationFields(fields["operation"], "type", "title", "planFile", "prompt", "provider", "model", "reasoningEffort"); err != nil {
			return nil, err
		}
		var plan boss.PlanRequest
		if err = json.Unmarshal(fields["operation"], &plan); err != nil {
			return nil, err
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		session, project, err := b.CreatePlan(ctx, agent, plan)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": map[string]any{"type": "session", "session": session, "project": project}}})
	case "instructionPin":
		if b.InstructionPins == nil {
			return nil, errors.New("instruction pins are unavailable")
		}
		op, err := bossOperationFields(fields["operation"], "type", "action")
		if err != nil {
			return nil, err
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		result, err := b.InstructionPins(ctx, agent, op["action"])
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": result}})
	case "reportBlocker":
		if agent == "" {
			return nil, errors.New("only a Boss employee can report a blocker")
		}
		if b.ReportBlocker == nil {
			return nil, errors.New("Boss reporting is unavailable")
		}
		op, err := bossOperationFields(fields["operation"], "type", "message")
		if err != nil {
			return nil, err
		}
		var message string
		if json.Unmarshal(op["message"], &message) != nil {
			return nil, errors.New("a blocker report needs a message")
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		if err = b.ReportBlocker(ctx, agent, message); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
	case "markGoalsViewed", "markEmployeeViewed", "setEmployeeAttention", "personaDefault", "upsertPersona", "deletePersona", "setEmployeeIcon", "rename", "renameEmployee", "regenerateAvatar", "setAvatarStyle", "updatePlanItems", "setPlanItemState", "setPlanOutcome", "createOutcome", "setOutcomeWaiting", "attachPlan", "setOutcomeState", "resolveHandoff":
		if b.EditRoster == nil {
			return nil, errors.New("Boss edits are unavailable")
		}
		keys := []string{"type", "plan"}
		switch kind {
		case "markGoalsViewed":
			keys = []string{"type"}
		case "markEmployeeViewed":
			keys = []string{"type", "sessionId"}
		case "setEmployeeAttention":
			keys = []string{"type", "sessionId", "needsAttention"}
		case "rename":
			keys = []string{"type", "name"}
		case "personaDefault":
			keys = []string{"type", "action"}
		case "upsertPersona":
			keys = []string{"type", "persona"}
		case "deletePersona":
			keys = []string{"type", "personaId"}
		case "setEmployeeIcon":
			keys = []string{"type", "sessionId", "icon"}
		case "renameEmployee":
			keys = []string{"type", "name", "sessionId"}
		case "regenerateAvatar":
			keys = []string{"type", "sessionId"}
		case "setAvatarStyle":
			if agent != "" {
				return nil, errors.New("only a human can select avatar styles")
			}
			keys = []string{"type", "sessionId", "avatarStyle"}
		case "setOutcomeState":
			keys = []string{"type", "outcome", "state", "evidence"}
		case "resolveHandoff":
			keys = []string{"type", "outcome", "handoff", "decision"}
		case "createOutcome":
			keys = []string{"type", "outcome", "successCriteria"}
		case "setOutcomeWaiting":
			keys = []string{"type", "outcome", "waiting", "snoozedUntil"}
		case "attachPlan":
			keys = append(keys, "outcome")
		case "updatePlanItems":
			keys = append(keys, "items")
		case "setPlanItemState":
			keys = append(keys, "item", "state")
		case "setPlanOutcome":
			keys = append(keys, "outcome")
		}
		op, err := bossOperationFields(fields["operation"], keys...)
		if err != nil {
			return nil, err
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		if kind == "personaDefault" {
			action, err := commandFields(op["action"], false)
			if err != nil {
				return nil, err
			}
			if string(action["type"]) == `"inspect"` {
				if _, err = bossOperationFields(op["action"], "type"); err != nil {
					return nil, err
				}
				if b.PersonaDefaults == nil {
					return nil, errors.New("persona inspection unavailable")
				}
				result, err := b.PersonaDefaults(ctx, agent)
				if err != nil {
					return nil, err
				}
				return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": result}})
			}
		}
		state, err := b.EditRoster(ctx, agent, op)
		switch kind {
		case "markGoalsViewed", "markEmployeeViewed", "setEmployeeAttention":
			return bossOperationResult(map[string]string{"type": "saved"}, err)
		}
		if err != nil {
			return nil, err
		}
		return bossViewOutcome(state, agent)
	case "writeFile", "readFile", "listFiles", "createFolder", "previewPlan":
		if b.FileOperation == nil {
			return nil, errors.New("Boss files are unavailable")
		}
		key := "path"
		if kind == "previewPlan" {
			key = "plan"
		}
		names := []string{"type", key}
		if kind == "writeFile" {
			names = append(names, "content")
		}
		op, err := bossOperationFields(fields["operation"], names...)
		if err != nil {
			return nil, err
		}
		var name, content *string
		if json.Unmarshal(op[key], &name) != nil || name == nil {
			return nil, errors.New("invalid Boss file path")
		}
		body := ""
		if kind == "writeFile" {
			if json.Unmarshal(op["content"], &content) != nil || content == nil {
				return nil, errors.New("invalid Boss file content")
			}
			body = *content
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		return bossOperationResult(b.FileOperation(ctx, agent, kind, *name, body))
	}
	if kind == "setResourcePolicy" {
		if _, err = bossOperationFields(fields["operation"], "type", "expectedRevision", "modelLimits", "host"); err != nil {
			return nil, err
		}
		if b.SetResourcePolicy == nil {
			return nil, errors.New("Boss policy service is unavailable")
		}
		if _, err = b.enabledSettings(); err != nil {
			return nil, err
		}
		policy, err := b.SetResourcePolicy(ctx, agent, fields["operation"])
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": map[string]any{"type": "resourcePolicySet", "policy": policy}}})
	}
	if kind == "taskHandoffs" {
		return b.taskHandoffs(ctx, agent, fields["operation"])
	}
	if kind == "resourceStatus" || kind == "clearResourceLock" {
		keys := []string{"type"}
		if kind == "clearResourceLock" {
			keys = append(keys, "reservationId")
		}
		op, err := bossOperationFields(fields["operation"], keys...)
		if err != nil {
			return nil, err
		}
		var clearID string
		if kind == "clearResourceLock" {
			if json.Unmarshal(op["reservationId"], &clearID) != nil {
				return nil, errors.New("invalid reservation ID")
			}
			clearID, err = wireuuid.Normalize(clearID)
			if err != nil {
				return nil, err
			}
		}
		if agent != "" {
			return nil, errors.New("only a human can manage host resources")
		}
		if b.Resources == nil {
			return nil, errors.New("Boss resource service is unavailable")
		}
		if _, err = b.activateEnabled(ctx); err != nil {
			return nil, err
		}
		status, err := b.Resources(clearID)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": map[string]any{"type": "resources", "status": status}}})
	}
	if (kind == "transcript" || kind == "historySearch") && b.History != nil {
		if b.ReadSettings == nil || b.Activate == nil || b.History.DB == nil {
			return nil, errors.New("Boss history service is unavailable")
		}
		raw, err := b.ReadSettings()
		var settings struct {
			Boss    bool `json:"boss_experiment_enabled"`
			Counsel bool `json:"counsel_experiment_enabled"`
			Tools   bool `json:"agent_tools_enabled"`
		}
		settings.Boss = true
		if err != nil || json.Unmarshal(raw, &settings) != nil || !settings.Boss {
			return nil, errors.New("Boss is disabled by the experiment setting")
		}
		if agent != "" {
			if b.FenceCaller != nil {
				if err := b.FenceCaller(ctx, agent); err != nil {
					return nil, err
				}
			}
			authority, err := boss.ReadSearchAuthority(ctx, b.History.DB, agent)
			if err != nil {
				return nil, err
			}
			if authority.Counsel && !settings.Counsel {
				return nil, errors.New("Counsel is disabled by the experiment setting")
			}
		}
		if err := b.Activate(ctx); err != nil {
			return nil, err
		}
		if kind == "transcript" {
			reads := AgentReadBackend{DB: b.History.DB, Sessions: b.History.Sessions, ToolsEnabled: func() bool { return settings.Tools }}
			return reads.read(ctx, fields["operation"], agent, true)
		}
		return b.History.search(ctx, fields["operation"], agent, "", true)
	}
	if kind == "terminal" {
		return b.requestTerminal(ctx, agent, fields["operation"])
	}
	if kind == "speak" || kind == "browse" {
		return b.liveRequest(ctx, agent, kind, fields["operation"])
	}
	if kind == "open" && b.Open != nil {
		if agent != "" {
			return nil, errors.New("only the human can open the boss")
		}
		fields, err := bossOperationFields(fields["operation"], "type", "provider", "model", "mode")
		if err != nil {
			return nil, err
		}
		var provider, mode string
		var model *string
		if json.Unmarshal(fields["provider"], &provider) != nil || provider == "" ||
			json.Unmarshal(fields["mode"], &mode) != nil || mode == "" ||
			(fields["model"] != nil && json.Unmarshal(fields["model"], &model) != nil) {
			return nil, errors.New("invalid Boss open options")
		}
		if b.Activate == nil {
			return nil, errors.New("Boss service is unavailable")
		}
		session, project, err := b.Open(ctx, provider, model, mode)
		if err != nil {
			return nil, err
		}
		if err := b.Activate(ctx); err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "boss", "result": map[string]any{"type": "session", "session": session, "project": project},
		}})
	}
	if kind == "automation" && b.ListAutomations != nil {
		operation, err := bossOperationFields(fields["operation"], "type", "action")
		if err != nil {
			return nil, err
		}
		action, err := exactObject(operation["action"], "type", "automationId", "input")
		if err != nil {
			return nil, err
		}
		var state AutomationDocument
		var kind string
		if err := json.Unmarshal(action["type"], &kind); err != nil {
			return nil, err
		}
		_, hasID := action["automationId"]
		_, hasInput := action["input"]
		switch kind {
		case "list":
			if hasID || hasInput {
				return nil, errors.New("Boss automation list takes no arguments")
			}
			state, err = b.ListAutomations(ctx, agent)
		case "create", "update", "pause", "resume", "delete":
			if b.WriteAutomation == nil {
				return nil, errors.New("automation changes are unavailable")
			}
			if agent != "" && (!request.StableIngress || request.SessionID != agent) {
				return nil, errors.New("Boss agent automation changes require scoped runtime ingress")
			}
			var id string
			if kind == "create" || kind == "update" {
				if hasID || !hasInput {
					return nil, errors.New("automation create and update require an input")
				}
			} else if hasInput || json.Unmarshal(action["automationId"], &id) != nil {
				return nil, errors.New("automation pause, resume, and delete require an ID")
			}
			state, err = b.WriteAutomation(ctx, agent, kind, id, action["input"])
		default:
			return nil, errors.New("Boss automation operation is unavailable")
		}
		if err != nil {
			return nil, err
		}
		if agent != "" {
			for _, definition := range state.Definitions {
				delete(definition, "webhookSecret")
			}
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "boss", "result": map[string]any{"type": "automations", "state": state},
		}})
	}
	if kind == "context" && b.Context != nil || kind == "roster" && b.Roster != nil {
		if _, err := bossOperationFields(fields["operation"], "type"); err != nil {
			return nil, err
		}
		render := b.Context
		if kind == "roster" {
			if _, err = b.activateEnabled(ctx); err != nil {
				return nil, err
			}
			render = b.Roster
		}
		digest, err := render(ctx, agent)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "boss", "result": map[string]any{"type": kind, kind: digest},
		}})
	}
	if (kind == "setProjectSubmissions" || kind == "setProjectQaBranch") && b.ConfigureProjectSubmission != nil {
		return b.projectSubmissionOperation(ctx, agent, kind, fields["operation"])
	}
	if kind == "projects" && b.ListProjects != nil {
		operation, err := bossOperationFields(fields["operation"], "type", "action")
		if err != nil {
			return nil, err
		}
		action, err := exactObject(operation["action"], "type", "selector")
		if err != nil {
			return nil, err
		}
		projects, err := b.ListProjects(ctx, agent)
		if err != nil {
			return nil, err
		}
		var result any
		switch string(action["type"]) {
		case `"list"`:
			if _, supplied := action["selector"]; supplied {
				return nil, errors.New("Boss project list does not take a selector")
			}
			result = map[string]any{"type": "projects", "projects": projects}
		case `"resolve"`:
			project, err := ResolveBossProject(projects, action["selector"])
			if err != nil {
				return nil, err
			}
			result = map[string]any{"type": "project", "project": project}
		default:
			return nil, errors.New("Boss project operation is unavailable")
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "boss", "result": result,
		}})
	}
	if kind != "view" || (agent != "" && b.FenceCaller == nil) {
		return b.forward(ctx, request, agent)
	}
	if _, err = bossOperationFields(fields["operation"], "type"); err != nil {
		return nil, err
	}
	if b.Activate == nil || b.Snapshot == nil {
		return nil, errors.New("Boss service is unavailable")
	}
	if agent != "" {
		if err = b.FenceCaller(ctx, agent); err != nil {
			return nil, err
		}
	}
	if err = b.Activate(ctx); err != nil {
		return nil, err
	}
	state, err := b.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	if len(state) == 0 {
		return nil, errors.New("Boss state is unavailable")
	}
	return bossViewOutcome(state, agent)
}

func bossViewOutcome(state json.RawMessage, agent string) (json.RawMessage, error) {
	state, err := boss.ProjectComposerControls(state)
	if err != nil {
		return nil, err
	}
	if agent != "" {
		state, err = boss.ProjectScopedView(state, agent)
		if err != nil {
			return nil, err
		}
	}
	type stateResult struct {
		Type  string          `json:"type"`
		State json.RawMessage `json:"state"`
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "boss", "result": stateResult{Type: "state", State: state},
	}})
}

func (b *BossViewBackend) forward(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}

type bossViewSettings struct {
	Counsel bool   `json:"counsel_experiment_enabled"`
	Enabled bool   `json:"boss_experiment_enabled"`
	QA      string `json:"qa_branch"`
}

func (b *BossViewBackend) activateEnabled(ctx context.Context) (bossViewSettings, error) {
	settings, err := b.enabledSettings()
	if err != nil {
		return settings, err
	}
	return settings, b.Activate(ctx)
}
func (b *BossViewBackend) enabledSettings() (bossViewSettings, error) {
	settings := bossViewSettings{Enabled: true}
	if b.ReadSettings == nil || b.Activate == nil {
		return settings, errors.New("Boss service is unavailable")
	}
	raw, err := b.ReadSettings()
	if err != nil || json.Unmarshal(raw, &settings) != nil || !settings.Enabled {
		return settings, errors.New("Boss is disabled by the experiment setting")
	}
	return settings, nil
}

// Plan contract failures carry a typed rejection in a successful RPC, so
// clients can refresh a stale preview without treating it as a transport error.
func bossOperationResult(result any, err error) (json.RawMessage, error) {
	if err != nil {
		var rejection *boss.PlanBindingError
		if !errors.As(err, &rejection) {
			return nil, err
		}
		result = map[string]any{"type": "planRejected", "error": rejection}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": result}})
}
