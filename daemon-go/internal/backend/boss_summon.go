package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type BossSummonRequest struct {
	PersonaID, Provider, Model, ReasoningEffort, ServiceTier                         *string
	JobTitle, Prompt, Project, WorkGoal                                              string
	Workspace, BaseBranch, AdoptWorktree                                             *string
	BossAuthority, AllowBurst, FinishesOutcome, NeedsAttention                       bool
	GroupID, OutcomeID, AfterSuccess, Plan, Item, AssignmentKind, Purpose, RequestID *string
	Priority                                                                         *int64
	Prerequisites                                                                    []string
	Permissions, Icon, Resources, NewOutcome                                         json.RawMessage
}

type BossSummonAdmission struct {
	Provider        string            `json:"provider"`
	Model           string            `json:"model"`
	ReasoningEffort *string           `json:"reasoningEffort,omitempty"`
	QueuePosition   *uint64           `json:"queuePosition,omitempty"`
	BlockedBy       []json.RawMessage `json:"blockedBy,omitempty"`
	ForceStart      bool              `json:"forceStart"`
}

type BossSummonResult struct {
	SessionID string               `json:"sessionId"`
	State     string               `json:"state"`
	Admission *BossSummonAdmission `json:"admission,omitempty"`
}

// BossSummonBackend handles the summon wire contract. Submit owns caller
// authority, request-id deduplication, project and persona resolution, and
// the transactional enqueue. It returns the observed admission after enqueue.
type BossSummonBackend struct {
	Enabled  func(context.Context) bool
	Submit   func(context.Context, string, BossSummonRequest) (BossSummonResult, error)
	Fallback transport.RequestBackend
}

func (b *BossSummonBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err = json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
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
	if kind != "summon" {
		return b.forward(ctx, request, agent)
	}
	if b.Enabled == nil || !b.Enabled(ctx) {
		return nil, errors.New("Boss is disabled by the experiment setting")
	}
	if b.Submit == nil {
		return nil, errors.New("Boss summon service is unavailable")
	}
	input, err := decodeBossSummon(fields["operation"])
	if err != nil {
		return nil, err
	}
	if agent != "" {
		if !request.StableIngress || request.SessionID != agent {
			return nil, errors.New("Boss agent summon requires scoped runtime ingress")
		}
		if input.RequestID == nil {
			id, err := wireuuid.Normalize(request.RequestID)
			if err != nil || id == "" || id == "00000000-0000-0000-0000-000000000000" {
				return nil, errors.New("Boss agent summon requires an ingress request ID")
			}
			input.RequestID = &id
		}
	}
	result, err := b.Submit(ctx, agent, input)
	if err != nil {
		return bossOperationResult(nil, err)
	}
	return bossSummonedOutcome(result)
}

func bossSummonedOutcome(result BossSummonResult) (json.RawMessage, error) {
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "boss", "result": struct {
			Type string `json:"type"`
			BossSummonResult
		}{Type: "summoned", BossSummonResult: result},
	}})
}

func (b *BossSummonBackend) forward(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}

func decodeBossSummon(raw json.RawMessage) (BossSummonRequest, error) {
	var input BossSummonRequest
	fields, err := bossOperationFields(raw, "type", "personaId", "jobTitle", "name", "prompt", "project", "provider", "model", "reasoningEffort",
		"serviceTier", "workspace", "baseBranch", "adoptWorktree", "permissions", "bossAuthority", "workGoal", "icon", "resources",
		"allowBurst", "groupId", "priority", "outcomeId", "newOutcome", "afterSuccess", "finishesOutcome", "prerequisites",
		"plan", "assignmentKind", "purpose", "item", "requestId", "needsAttention")
	if err != nil {
		return input, err
	}
	for _, key := range []string{"prompt", "project", "bossAuthority", "allowBurst", "workGoal", "finishesOutcome", "prerequisites", "needsAttention"} {
		if string(fields[key]) == "null" {
			return input, errors.New("invalid null Boss summon field: " + key)
		}
	}
	if fields["jobTitle"] != nil && fields["name"] != nil {
		return input, errors.New("Boss summon contains duplicate job title")
	}
	title := fields["jobTitle"]
	if title == nil {
		title = fields["name"]
	}
	if len(title) == 0 || string(title) == "null" || json.Unmarshal(title, &input.JobTitle) != nil {
		return input, errors.New("Boss summon requires a job title")
	}
	if err = json.Unmarshal(raw, &input); err != nil {
		return BossSummonRequest{}, err
	}
	if len(input.Permissions) > 0 && string(input.Permissions) != "null" {
		input.Permissions, err = normalizePermissionOverrides(input.Permissions)
		if err != nil {
			return BossSummonRequest{}, err
		}
	}
	if strings.TrimSpace(input.Project) == "" || strings.TrimSpace(input.JobTitle) == "" || strings.TrimSpace(input.Prompt) == "" {
		return BossSummonRequest{}, errors.New("Boss summon requires a project, title, and prompt")
	}
	if input.WorkGoal != "assistant" && input.WorkGoal != "actor" {
		return BossSummonRequest{}, errors.New("new errands and goals are retired. Use boss assist or boss act.")
	}
	for _, value := range []*string{input.PersonaID, input.OutcomeID, input.Item, input.RequestID} {
		if value != nil {
			*value, err = wireuuid.Normalize(*value)
			if err != nil {
				return BossSummonRequest{}, err
			}
		}
	}
	for i, id := range input.Prerequisites {
		input.Prerequisites[i], err = wireuuid.Normalize(id)
		if err != nil {
			return BossSummonRequest{}, err
		}
	}
	if input.Workspace != nil {
		switch *input.Workspace {
		case "local":
		case "worktree":
			if input.BaseBranch == nil || strings.TrimSpace(*input.BaseBranch) == "" {
				return BossSummonRequest{}, errors.New("worktree summon requires a base branch")
			}
		case "adopt":
			if input.AdoptWorktree == nil || strings.TrimSpace(*input.AdoptWorktree) == "" {
				return BossSummonRequest{}, errors.New("adopt summon requires a worktree")
			}
		default:
			return BossSummonRequest{}, errors.New("invalid Boss summon workspace")
		}
	}
	return input, nil
}

// BossOperation denies unknown fields on the wire. exactObject also checks
// each recognized field for duplicates and validates JSON Unicode.
func bossOperationFields(raw json.RawMessage, names ...string) (map[string]json.RawMessage, error) {
	fields, err := exactObject(raw, names...)
	if err != nil {
		return nil, err
	}
	var all map[string]json.RawMessage
	if json.Unmarshal(raw, &all) != nil || len(all) != len(fields) {
		return nil, errors.New("unknown Boss operation field")
	}
	return fields, nil
}

// Rust serializes every absent override as null when fingerprinting a summon.
// Keep empty lists and false distinct from inherited permission fields.
func normalizePermissionOverrides(raw json.RawMessage) (json.RawMessage, error) {
	keys := []string{"bucketIds", "integrationIds", "summonEmployees", "computerUse"}
	fields, err := bossOperationFields(raw, keys...)
	if err != nil {
		return nil, err
	}
	for _, key := range keys {
		value := fields[key]
		if len(value) == 0 || string(value) == "null" {
			fields[key] = json.RawMessage("null")
			continue
		}
		switch key {
		case "bucketIds", "integrationIds":
			var ids []*string
			if err = json.Unmarshal(value, &ids); err != nil {
				return nil, err
			}
			for _, id := range ids {
				if id == nil {
					return nil, errors.New("invalid permission id")
				}
			}
		default:
			var enabled bool
			if err = json.Unmarshal(value, &enabled); err != nil {
				return nil, err
			}
		}
	}
	return json.Marshal(fields)
}
