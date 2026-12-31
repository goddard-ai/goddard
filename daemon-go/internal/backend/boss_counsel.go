package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func (b *BossViewBackend) handleCounsel(ctx context.Context, agent string, raw json.RawMessage) (json.RawMessage, error) {
	op, err := bossOperationFields(raw, "type", "action")
	if err != nil {
		return nil, err
	}
	action, err := commandFields(op["action"], false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(action["type"], &kind) != nil {
		return nil, errors.New("invalid Counsel action")
	}
	keys := []string{"type"}
	switch kind {
	case "send":
		keys = append(keys, "id", "expectedRevision")
	case "decide":
		keys = append(keys, "id", "expectedRevision", "decision")
	case "propose":
		keys = append(keys, "title", "reason", "instruction", "sources", "replaces")
	case "complete":
		keys = append(keys, "id", "expectedRevision", "evidence")
	case "open":
		keys = append(keys, "provider", "model", "mode")
	case "view", "regenerateAvatar":
	case "rename":
		keys = append(keys, "name")
	default:
		return nil, errors.New("unsupported Counsel action")
	}
	if action, err = bossOperationFields(op["action"], keys...); err != nil {
		return nil, err
	}
	settings, err := b.activateEnabled(ctx)
	if err != nil {
		return nil, err
	}
	if !settings.Counsel {
		return nil, errors.New("Counsel is disabled by the experiment setting")
	}
	if kind == "send" && (agent == "" || !IsCounselIngress(ctx, agent)) {
		return nil, errors.New("only Counsel can deliver an approved recommendation")
	}
	recommendation := kind == "propose" || kind == "complete" || kind == "send"
	if agent != "" {
		if kind == "decide" {
			return nil, errors.New("only the human can approve, defer, or dismiss Counsel recommendations")
		}
		if kind == "open" {
			return nil, errors.New("only the human can open Counsel")
		}
		if (kind != "view" && !recommendation) || (b.FenceCaller == nil && !IsCounselIngress(ctx, agent)) {
			return nil, errors.New("only the human can change Counsel's identity")
		}
		if b.FenceCaller != nil {
			if err = b.FenceCaller(ctx, agent); err != nil {
				return nil, err
			}
		}
	}
	if kind == "open" {
		if b.OpenCounsel == nil {
			return nil, errors.New("Counsel chat is unavailable")
		}
		var opts struct {
			Provider, Mode string
			Model          *string
		}
		if json.Unmarshal(op["action"], &opts) != nil || opts.Provider == "" || opts.Mode == "" {
			return nil, errors.New("invalid Counsel open options")
		}
		session, project, err := b.OpenCounsel(ctx, opts.Provider, opts.Model, opts.Mode)
		return bossOperationResult(map[string]any{"type": "session", "session": session, "project": project}, err)
	}
	var roster json.RawMessage
	if recommendation || kind == "decide" {
		if b.CounselRecommendation == nil {
			return nil, errors.New("Counsel recommendations are unavailable")
		}
		roster, err = b.CounselRecommendation(ctx, agent, action)
	} else if kind == "view" {
		if b.Snapshot == nil {
			return nil, errors.New("Counsel state unavailable")
		}
		roster, err = b.Snapshot(ctx)
	} else {
		if b.EditRoster == nil {
			return nil, errors.New("Counsel identity unavailable")
		}
		roster, err = b.EditRoster(ctx, agent, op)
	}
	if err != nil {
		return nil, err
	}
	state, err := boss.CounselState(roster, agent)
	return bossOperationResult(map[string]any{"type": "counsel", "state": state}, err)
}

type counselIngressKey struct{}

// IsCounselIngress identifies only requests that passed the scoped ingress
// checks. Recheck the current roster before returning the requested data.
func IsCounselIngress(ctx context.Context, task string) bool {
	return task != "" && ctx.Value(counselIngressKey{}) == task
}

// Keep Counsel on its own allowlist, including after the runtime reattaches.
type counselIngress struct {
	backend       transport.RequestBackend
	task, runtime string
	access        func(context.Context, string) (bool, error)
}

func (c counselIngress) Handle(ctx context.Context, req transport.Request, agent string) (json.RawMessage, error) {
	denied := errors.New("this command is unavailable to Counsel")
	if !req.StableIngress || agent != c.task || req.SessionID != c.task || req.RuntimeID != c.runtime {
		return nil, denied
	}
	fields, err := commandFields(req.Command, false)
	if err != nil {
		return nil, err
	}
	switch string(fields["type"]) {
	case `"agentReadSession"`, `"agentHistorySearch"`:
	case `"boss"`:
		command, err := bossOperationFields(req.Command, "type", "operation")
		if err != nil {
			return nil, err
		}
		op, err := commandFields(command["operation"], false)
		if err != nil {
			return nil, err
		}
		switch string(op["type"]) {
		case `"context"`, `"roster"`, `"transcript"`, `"historySearch"`:
		case `"counsel"`, `"projects"`:
			operation, err := bossOperationFields(command["operation"], "type", "action")
			if err != nil {
				return nil, err
			}
			action, err := commandFields(operation["action"], false)
			if err != nil {
				return nil, err
			}
			if string(op["type"]) == `"counsel"` {
				switch string(action["type"]) {
				case `"view"`, `"propose"`, `"complete"`, `"send"`:
				default:
					return nil, denied
				}
			} else if string(action["type"]) != `"list"` && string(action["type"]) != `"resolve"` {
				return nil, denied
			}
		default:
			return nil, denied
		}
	default:
		return nil, denied
	}
	ok, err := c.access(ctx, agent)
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, denied
	}
	return c.backend.Handle(context.WithValue(ctx, counselIngressKey{}, agent), req, agent)
}
