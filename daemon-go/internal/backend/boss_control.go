package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BossControlBackend routes employee edits and lifecycle commands.
type BossControlBackend struct {
	Resume         func(context.Context, string, string, bool) error
	SetModel       func(context.Context, string, string, string, string, *string) error
	SetWorkspace   func(context.Context, string, string, string, *string) error
	Prompt         func(context.Context, string, boss.ControlPrompt) error
	SetResources   func(context.Context, string, string, json.RawMessage) error
	SetPermissions func(context.Context, string, string, json.RawMessage) error
	SetPersona     func(context.Context, string, string, *string) error
	SetPlan        func(context.Context, string, string, map[string]json.RawMessage) error
	SetPurpose     func(context.Context, string, string, string) error
	Enabled        func(context.Context) bool
	Composer       func(ctx context.Context, task, submission, prompt, delivery string) error
	StartNow       func(context.Context, string, string) (BossSummonResult, error)
	Stop           func(context.Context, string, string) error
	Fallback       transport.RequestBackend
}

func (b *BossControlBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err = json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	if kind == "employeeComposerPrompt" {
		if agent != "" {
			return nil, errors.New("employee composer intent requires a human client")
		}
		fields, err = exactObject(request.Command, "type", "viewedEmployeeId", "submissionId", "prompt", "delivery")
		if err != nil {
			return nil, err
		}
		var target, submission, prompt, delivery string
		if json.Unmarshal(fields["viewedEmployeeId"], &target) != nil || json.Unmarshal(fields["submissionId"], &submission) != nil || json.Unmarshal(fields["prompt"], &prompt) != nil || json.Unmarshal(fields["delivery"], &delivery) != nil {
			return nil, errors.New("invalid employee composer request")
		}
		target, err = wireuuid.Normalize(target)
		if err != nil {
			return nil, err
		}
		session, err := wireuuid.Normalize(request.SessionID)
		if err != nil || session != target {
			return nil, errors.New("composer target differs from viewed employee")
		}
		submission, err = wireuuid.Normalize(submission)
		if err != nil {
			return nil, err
		}
		if delivery != "queue" && delivery != "interrupt" && delivery != "steer" {
			return nil, errors.New("invalid employee prompt delivery")
		}
		if b.Enabled == nil || !b.Enabled(ctx) {
			return nil, errors.New("Boss is disabled by the experiment setting")
		}
		if strings.TrimSpace(prompt) == "" {
			return nil, errors.New("employee prompts cannot be empty")
		}
		if b.Composer == nil {
			return nil, errors.New("employee composer is unavailable")
		}
		if err := b.Composer(ctx, target, submission, prompt, delivery); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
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
	if kind == "resume" || kind == "retryPlanReview" {
		op, err := bossOperationFields(fields["operation"], "type", "sessionId")
		if err != nil {
			return nil, err
		}
		var id string
		if err = json.Unmarshal(op["sessionId"], &id); err != nil {
			return nil, err
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		if b.Enabled == nil || !b.Enabled(ctx) || b.Resume == nil {
			return nil, errors.New("Boss control service is unavailable")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.Resume(ctx, agent, id, kind == "retryPlanReview"))
	}
	if kind != "control" {
		return b.forward(ctx, request, agent)
	}
	operation, err = bossOperationFields(fields["operation"], "type", "sessionId", "action")
	if err != nil {
		return nil, err
	}
	action, err := commandFields(operation["action"], false)
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(action["type"], &kind); err != nil {
		return nil, err
	}
	keys := []string{"type"}
	switch kind {
	case "stop", "startNow":
	case "prompt":
		keys = append(keys, "prompt", "delivery")
	case "steer":
		keys = append(keys, "prompt", "jobTitle")
	case "setModel":
		// Older clients supplied interrupt. Rust ignores it and determines
		// whether to interrupt from the current turn.
		keys = append(keys, "provider", "model", "reasoningEffort", "interrupt")
	case "setWorkspace":
		keys = append(keys, "workspace", "baseBranch")
	case "setResources":
		keys = append(keys, "resources")
	case "setPermissions":
		keys = append(keys, "permissions")
	case "setPersona":
		keys = append(keys, "personaId")
	case "setPlan":
		keys = append(keys, "plan", "item")
	case "setPurpose":
		keys = append(keys, "purpose")
	default:
		return b.forward(ctx, request, agent)
	}
	if action, err = bossOperationFields(operation["action"], keys...); err != nil {
		return nil, err
	}
	if b.Enabled == nil || !b.Enabled(ctx) {
		return nil, errors.New("Boss control service is unavailable")
	}
	var id string
	if err = json.Unmarshal(operation["sessionId"], &id); err != nil {
		return nil, err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	if kind == "prompt" || kind == "steer" {
		if b.Prompt == nil {
			return nil, errors.New("Boss employee prompts are unavailable")
		}
		input := boss.ControlPrompt{Sender: agent, Delivery: "interrupt"}
		if json.Unmarshal(action["prompt"], &input.Prompt) != nil || strings.TrimSpace(input.Prompt) == "" {
			return nil, errors.New("employee prompts cannot be empty")
		}
		if kind == "steer" {
			input.Delivery = "steer"
			if raw := action["jobTitle"]; raw != nil && json.Unmarshal(raw, &input.JobTitle) != nil {
				return nil, errors.New("invalid employee job title")
			}
		} else if raw := action["delivery"]; raw != nil && json.Unmarshal(raw, &input.Delivery) != nil {
			return nil, errors.New("invalid employee prompt delivery")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.Prompt(ctx, id, input))
	}
	if kind == "setModel" {
		var provider, model string
		var effort *string
		if b.SetModel == nil || json.Unmarshal(action["provider"], &provider) != nil || provider == "" || json.Unmarshal(action["model"], &model) != nil || model == "" || action["reasoningEffort"] != nil && json.Unmarshal(action["reasoningEffort"], &effort) != nil {
			return nil, errors.New("invalid employee model selection")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetModel(ctx, agent, id, provider, model, effort))
	}
	if kind == "setWorkspace" {
		var workspace string
		var base *string
		if b.SetWorkspace == nil || json.Unmarshal(action["workspace"], &workspace) != nil || action["baseBranch"] != nil && json.Unmarshal(action["baseBranch"], &base) != nil {
			return nil, errors.New("invalid employee workspace selection")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetWorkspace(ctx, agent, id, workspace, base))
	}
	if kind == "setResources" {
		if b.SetResources == nil {
			return nil, errors.New("Boss resource control is unavailable")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetResources(ctx, agent, id, action["resources"]))
	}
	if kind == "setPermissions" {
		if b.SetPermissions == nil {
			return nil, errors.New("Boss permission control is unavailable")
		}
		changes, err := normalizePermissionOverrides(action["permissions"])
		if err != nil {
			return nil, err
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetPermissions(ctx, agent, id, changes))
	}
	if kind == "setPersona" {
		if b.SetPersona == nil {
			return nil, errors.New("Boss persona control is unavailable")
		}
		var persona *string
		if value, ok := action["personaId"]; ok {
			if err = json.Unmarshal(value, &persona); err != nil {
				return nil, err
			}
			if persona != nil {
				*persona, err = wireuuid.Normalize(*persona)
				if err != nil {
					return nil, err
				}
			}
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetPersona(ctx, agent, id, persona))
	}
	if kind == "setPlan" {
		if b.SetPlan == nil {
			return nil, errors.New("Boss plan control is unavailable")
		}
		return bossOperationResult(map[string]string{"type": "saved"}, b.SetPlan(ctx, agent, id, action))
	}
	if kind == "setPurpose" {
		var purpose string
		if json.Unmarshal(action["purpose"], &purpose) != nil || (purpose != "building" && purpose != "helping") {
			return nil, errors.New("unknown employee purpose")
		}
		if b.SetPurpose == nil {
			return nil, errors.New("Boss purpose control is unavailable")
		}
		if err = b.SetPurpose(ctx, agent, id, purpose); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
	}
	if kind == "stop" {
		if b.Stop == nil {
			return nil, errors.New("Boss stop service is unavailable")
		}
		if err := b.Stop(ctx, agent, id); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
	}
	if b.StartNow == nil {
		return nil, errors.New("Boss start-now service is unavailable")
	}
	result, err := b.StartNow(ctx, agent, id)
	if err != nil {
		return nil, err
	}
	return bossSummonedOutcome(result)
}

func (b *BossControlBackend) forward(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}
