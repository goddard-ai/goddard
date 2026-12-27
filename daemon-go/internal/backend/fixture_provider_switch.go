package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var providerDisplayNames = map[string]string{"antigravity": "Antigravity CLI", "amp": "Amp", "claude": "Claude Code", "codex": "Codex CLI", "copilot": "GitHub Copilot", "cursor": "Cursor CLI", "deepSeek": "DeepSeek Harness", "devin": "Devin CLI", "droid": "Droid", "fx": "Fx", "openCode": "OpenCode", "goose": "Goose", "grok": "Grok Build", "kimi": "Kimi Code", "muse": "Muse Code", "ohMyPi": "Oh My Pi", "pi": "Pi"}

func fixtureSwitchNotice(from, to string, restarted bool) string {
	result := "Switched provider — " + providerDisplayNames[from] + " → " + providerDisplayNames[to]
	if restarted {
		result += "; the earlier " + providerDisplayNames[to] + " session could not be resumed, so a new one was seeded with the full history"
	}
	return result
}

// switchSessionProvider is restricted to the marked English-language fixture,
// which has no Boss owner. Production needs the full localization and services.
func (b *FixtureMetadataBackend) switchSessionProvider(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("provider switches require user authority")
	}
	if b.Sessions == nil || b.SwitchGate == nil {
		return nil, errors.New("fixture provider switch is unavailable")
	}
	command, err := exactObject(request.Command, "type", "request")
	if err != nil {
		return nil, err
	}
	fields, err := exactObject(command["request"], "source", "historyGeneration", "boundary", "configuration", "resumeCursor", "handoff")
	if err != nil {
		return nil, err
	}
	boundary, err := exactObject(fields["boundary"], "messages", "blocks")
	if err != nil {
		return nil, err
	}
	var input storage.ProviderSwitch
	for key, dest := range map[string]any{"source": &input.Source, "historyGeneration": &input.HistoryGeneration, "handoff": &input.Handoff} {
		raw := bytes.TrimSpace(fields[key])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, dest) != nil {
			return nil, errors.New("invalid provider switch request")
		}
	}
	for key, dest := range map[string]*uint64{"messages": &input.Messages, "blocks": &input.Blocks} {
		raw := bytes.TrimSpace(boundary[key])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, dest) != nil {
			return nil, errors.New("invalid provider switch boundary")
		}
	}
	input.Configuration, input.ResumeCursor = fields["configuration"], fields["resumeCursor"]
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	input.NoticeID, err = runtimeUUID()
	if err != nil {
		return nil, err
	}
	commandID, err := runtimeUUID()
	if err != nil {
		return nil, err
	}
	input.Now = uint64(time.Now().Unix())
	if b.Now != nil {
		input.Now = b.Now()
	}
	input.NoticeText = fixtureSwitchNotice
	b.mu.Lock()
	defer b.mu.Unlock()
	var reply map[string]json.RawMessage
	err = b.SwitchGate(ctx, task, commandID, func(stop func() error) error {
		snapshot, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
		if err != nil {
			return err
		}
		var managed bool
		_ = json.Unmarshal(snapshot["boss_managed"], &managed)
		if managed {
			return errors.New("fixture daemon does not support Boss-managed tasks")
		}
		change, err := storage.PrepareProviderSwitch(snapshot, columns, input)
		if err != nil {
			return err
		}
		if err = stop(); err != nil {
			return err
		}
		if err = b.Sessions.CommitProviderSwitch(ctx, change); err != nil {
			return err
		}
		session, err := b.Sessions.Get(task)
		if err != nil {
			return err
		}
		reply = fixtureMetadataProjection(session)
		for _, key := range []string{"provider_cursor", "suspended_provider_sessions", "pending_provider_context"} {
			if value, ok := session[key]; ok {
				reply[key] = value
			}
		}
		var messages []json.RawMessage
		if err = json.Unmarshal(session["messages"], &messages); err != nil || len(messages) == 0 {
			return errors.New("provider switch notice is unavailable")
		}
		reply["messages"], _ = json.Marshal(messages[len(messages)-1:])
		return nil
	})
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "session", "session": reply}})
}
