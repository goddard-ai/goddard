package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AgentReadBackend supplies the scoped transcript pull used by side chats and
// agent tools. The fixture has no Boss authority and rejects managed tasks.
type AgentReadBackend struct {
	Sessions     *storage.LiveSessions
	ToolsEnabled func() bool
	Fallback     transport.RequestBackend
}

func (b *AgentReadBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "agentReadSession" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "taskId", "threadId", "provider", "turn")
	if err != nil {
		return nil, err
	}
	if b.Sessions == nil {
		return nil, errors.New("task state coordination unavailable")
	}
	optional := func(name string) (*string, error) {
		raw, ok := fields[name]
		if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, nil
		}
		var value *string
		if json.Unmarshal(raw, &value) != nil || value == nil {
			return nil, errors.New("invalid " + name)
		}
		return value, nil
	}
	task, err := optional("taskId")
	if err != nil {
		return nil, err
	}
	thread, err := optional("threadId")
	if err != nil {
		return nil, err
	}
	provider, err := optional("provider")
	if err != nil {
		return nil, err
	}
	if provider != nil {
		if _, _, ok := providers.FallbackCatalog(*provider, nil); !ok {
			return nil, errors.New("invalid provider")
		}
		if *provider == "openCode2" {
			canonical := "openCode"
			provider = &canonical
		}
	}
	var turn *uint64
	if raw, ok := fields["turn"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		if json.Unmarshal(raw, &turn) != nil || turn == nil {
			return nil, errors.New("invalid turn")
		}
	}
	caller := ""
	if agent != "" {
		caller, err = wireuuid.Normalize(agent)
		if err != nil {
			return nil, err
		}
	}
	target, err := resolveAgentTarget(ctx, b.Sessions, task, thread, provider, caller)
	if err != nil {
		return nil, err
	}
	targetRow, err := b.Sessions.Get(target)
	if err != nil {
		return nil, err
	}
	if targetRow == nil {
		return nil, fmt.Errorf("task %s is unknown to the daemon", target)
	}
	var callerRow map[string]json.RawMessage
	if caller != "" {
		callerRow, err = b.Sessions.Get(caller)
		if err != nil {
			return nil, err
		}
	}
	managed := func(row map[string]json.RawMessage) bool {
		var value bool
		_ = json.Unmarshal(row["boss_managed"], &value)
		return value
	}
	if managed(targetRow) || managed(callerRow) {
		return nil, errors.New("fixture does not support Boss-managed transcript authority")
	}
	var parent string
	if callerRow != nil {
		_ = json.Unmarshal(callerRow["side_chat_of"], &parent)
	}
	if caller != target && parent != target && (b.ToolsEnabled == nil || !b.ToolsEnabled()) {
		return nil, errors.New("agent tools are disabled")
	}
	session, err := b.Sessions.Hydrate(ctx, target)
	if err != nil {
		return nil, err
	}
	if session == nil {
		return nil, fmt.Errorf("task %s is unknown to the daemon", target)
	}
	if managed(session) {
		return nil, errors.New("fixture does not support Boss-managed transcript authority")
	}
	transcript, err := buildAgentTranscript(session, turn)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentSessionTranscript", "transcript": transcript}})
}
