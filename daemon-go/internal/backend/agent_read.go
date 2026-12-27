package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AgentReadBackend supplies the scoped transcript pull used by side chats and
// agent tools.
type AgentReadBackend struct {
	DB           *sql.DB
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
	return b.read(ctx, request.Command, agent, false)
}

func (b *AgentReadBackend) read(ctx context.Context, command json.RawMessage, agent string, bossOperation bool) (json.RawMessage, error) {
	var fields map[string]json.RawMessage
	var err error
	if bossOperation {
		fields, err = bossOperationFields(command, "type", "sessionId", "turn")
		if err == nil {
			if fields["sessionId"] == nil || string(fields["sessionId"]) == "null" {
				return nil, errors.New("missing transcript session")
			}
			fields["taskId"] = fields["sessionId"]
		}
	} else {
		fields, err = exactObject(command, "type", "taskId", "threadId", "provider", "turn")
	}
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
	authorize := func() error {
		if !b.Sessions.HasSession(target) {
			return fmt.Errorf("task %s is unknown to the daemon", target)
		}
		var callerRow map[string]json.RawMessage
		var err error
		var roster boss.TranscriptRoster
		if b.DB != nil {
			roster, err = boss.ReadTranscriptRoster(ctx, b.DB)
			if err != nil {
				return err
			}
		}
		managed := roster.Managed(caller) || roster.Managed(target)
		if (bossOperation || managed) && !roster.CanRead(caller, target) {
			return errors.New("persona does not grant access to this transcript")
		}
		if managed {
			return nil
		}
		if caller != "" && caller != target {
			callerRow, err = b.Sessions.Get(caller)
			if err != nil {
				return err
			}
		}
		if b.DB == nil {
			targetRow, err := b.Sessions.Get(target)
			if err != nil {
				return err
			}
			if string(targetRow["boss_managed"]) == "true" || string(callerRow["boss_managed"]) == "true" {
				return errors.New("Boss transcript authority unavailable")
			}
		}
		var parent string
		_ = json.Unmarshal(callerRow["side_chat_of"], &parent)
		if caller != target && parent != target && (b.ToolsEnabled == nil || !b.ToolsEnabled()) {
			return errors.New("agent tools are disabled")
		}
		return nil
	}
	if err := authorize(); err != nil {
		return nil, err
	}
	session, err := b.Sessions.Hydrate(ctx, target)
	if err != nil {
		return nil, err
	}
	if session == nil {
		return nil, fmt.Errorf("task %s is unknown to the daemon", target)
	}
	if err := authorize(); err != nil {
		return nil, err
	}
	transcript, err := buildAgentTranscript(session, turn)
	if err != nil {
		return nil, err
	}
	payload := map[string]any{"type": "agentSessionTranscript", "transcript": transcript}
	if bossOperation {
		payload = map[string]any{"type": "boss", "result": map[string]any{"type": "transcript", "transcript": transcript}}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": payload})
}
