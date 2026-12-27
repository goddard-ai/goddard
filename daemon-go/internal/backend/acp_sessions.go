package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

type acpReplay struct {
	provider, id string
	fallback     uint64
	history      nativeHistory
	activity     bool
}

func acpTime(value string) uint64 {
	stamp, err := time.Parse(time.RFC3339, value)
	if err != nil || stamp.Unix() < 0 {
		return 0
	}
	return uint64(stamp.Unix())
}

func acpMetaTime(meta map[string]json.RawMessage, key string) uint64 {
	for _, k := range []string{"cognition.ai/" + key, key} {
		var value *string
		if json.Unmarshal(meta[k], &value) == nil && value != nil {
			return acpTime(*value)
		}
	}
	return 0
}

func (r *acpReplay) update(raw json.RawMessage) error {
	var params struct {
		SessionID string
		Update    struct {
			SessionUpdate string
			Content       struct{ Text string }
			Meta          map[string]json.RawMessage `json:"_meta"`
		}
	}
	if json.Unmarshal(raw, &params) != nil || params.SessionID != r.id {
		return nil
	}
	u := params.Update
	at := acpMetaTime(u.Meta, "timestamp")
	created := at
	if created == 0 {
		created = r.fallback
	}
	h := &r.history
	text := u.Content.Text
	role := "assistant"
	switch u.SessionUpdate {
	case "user_message_chunk":
		if text == "" {
			return nil
		}
		role = "user"
		if r.activity || len(h.Turns) == 0 {
			id, err := runtimeUUID()
			if err != nil {
				return err
			}
			h.Turns = append(h.Turns, nativeTurn{ID: id, Number: len(h.Turns) + 1, Status: "completed", Started: true, Start: created})
			r.activity = false
		}
	case "agent_message_chunk", "agent_thought_chunk", "tool_call", "tool_call_update", "plan":
		r.activity = true
		if u.SessionUpdate != "agent_message_chunk" || (r.provider == "fx" && (strings.HasPrefix(text, "[context] ") || strings.HasPrefix(text, "skill discovery warning: "))) {
			text = ""
		}
	default:
		return nil
	}
	if len(h.Turns) == 0 {
		return nil
	}
	turn := &h.Turns[len(h.Turns)-1]
	if at > 0 && (turn.End == nil || at > *turn.End) {
		turn.End = &at
	}
	if text == "" {
		return nil
	}
	if len(h.Messages) > 0 {
		last := &h.Messages[len(h.Messages)-1]
		if last.TurnID != nil && *last.TurnID == turn.ID && last.Role == role {
			last.Content += text
			return nil
		}
	}
	id, err := runtimeUUID()
	if err != nil {
		return err
	}
	h.Messages = append(h.Messages, nativeMessage{ID: id, TurnID: &turn.ID, Role: role, Content: text, Created: created})
	return nil
}

func (r *acpReplay) finish() nativeHistory {
	h := r.history
	keep := map[string]bool{}
	for i := range h.Turns {
		t := &h.Turns[i]
		if t.End == nil || *t.End < t.Start {
			t.End = &t.Start
		}
		if i >= len(h.Turns)-100 {
			keep[t.ID] = true
		}
	}
	messages := []nativeMessage{}
	for _, m := range h.Messages {
		if m.TurnID != nil && keep[*m.TurnID] {
			messages = append(messages, m)
		}
	}
	h.Messages = messages
	return h
}

type sessionRPCClient struct {
	ctx    context.Context
	input  *json.Encoder
	lines  <-chan []byte
	replay *acpReplay
	next   int
}

func (c *sessionRPCClient) call(method string, params any, result any) error {
	c.next++
	if err := c.input.Encode(map[string]any{"jsonrpc": "2.0", "id": c.next, "method": method, "params": params}); err != nil {
		return err
	}
	var grace <-chan time.Time
	for {
		select {
		case <-c.ctx.Done():
			return c.ctx.Err()
		case <-grace:
			return nil
		case line, ok := <-c.lines:
			if !ok {
				if grace != nil {
					return nil
				}
				return errors.New("session provider disconnected")
			}
			var msg struct {
				ID, Params, Result, Error json.RawMessage
				Method                    string
			}
			if json.Unmarshal(line, &msg) != nil {
				continue
			}
			if msg.Method != "" {
				if len(msg.ID) > 0 {
					// Catalog clients have no filesystem, terminal or approval authority.
					if err := c.input.Encode(map[string]any{"jsonrpc": "2.0", "id": msg.ID, "error": map[string]any{"code": -32601, "message": "Method not found"}}); err != nil {
						return err
					}
				} else if c.replay != nil && method == "session/load" && msg.Method == "session/update" {
					if err := c.replay.update(msg.Params); err != nil {
						return err
					}
				}
				continue
			}
			var id int
			if grace != nil || json.Unmarshal(msg.ID, &id) != nil || id != c.next {
				continue
			}
			if (msg.Error != nil && string(msg.Error) != "null") || json.Unmarshal(msg.Result, result) != nil {
				return fmt.Errorf("invalid provider response to %s", method)
			}
			if method != "session/load" {
				return nil
			}
			grace = time.After(50 * time.Millisecond)
		}
	}
}

func (b *FixtureProviderProbeBackend) acpSessions(parent context.Context, binary, provider, cwd string, limit int, replay *acpReplay) ([]nativeSessionSummary, bool, error) {
	ctx, cancel := context.WithTimeout(parent, 20*time.Second)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil, false, ctx.Err()
	}
	args := []string{"acp"}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, false, err
	}
	switch provider {
	case "droid":
		args = []string{"exec", "--output-format", "acp"}
	case "grok":
		args = []string{"agent", "stdio"}
		env = append(env, "GROK_OAUTH2_REFERRER=waku")
	}
	client, closeClient, err := startSessionRPC(ctx, binary, cwd, env, args...)
	if err != nil {
		return nil, false, err
	}
	defer closeClient()
	client.replay = replay
	var init struct {
		ProtocolVersion   int
		AgentCapabilities struct {
			LoadSession         bool
			SessionCapabilities struct{ List *struct{} }
		}
	}
	err = client.call("initialize", map[string]any{"protocolVersion": 1, "clientCapabilities": map[string]any{"terminal": false}, "clientInfo": map[string]any{"name": "waku", "version": "0.1.0"}}, &init)
	if err != nil {
		return nil, false, err
	}
	if init.ProtocolVersion != 1 {
		return nil, false, errors.New("unsupported ACP protocol version")
	}
	if replay != nil {
		if !init.AgentCapabilities.LoadSession {
			return nil, false, errors.New("provider does not support session/load")
		}
		err := client.call("session/load", map[string]any{"sessionId": replay.id, "cwd": cwd, "mcpServers": []any{}}, &struct{}{})
		return nil, false, err
	}
	if init.AgentCapabilities.SessionCapabilities.List == nil {
		return nil, true, nil
	}
	var items []nativeSessionSummary
	seen, cursors := map[string]bool{}, map[string]bool{}
	params := map[string]string{}
	for range 20 {
		var page struct {
			Sessions []struct {
				SessionID, CWD, Title, UpdatedAt string
				Meta                             map[string]json.RawMessage `json:"_meta"`
			}
			NextCursor string
		}
		if err := client.call("session/list", params, &page); err != nil {
			return nil, false, err
		}
		for _, row := range page.Sessions {
			id := row.SessionID
			if strings.TrimSpace(id) == "" || !filepath.IsAbs(row.CWD) || seen[id] {
				continue
			}
			seen[id] = true
			updated := acpTime(row.UpdatedAt)
			created := acpMetaTime(row.Meta, "createdAt")
			if created == 0 {
				created = updated
			}
			title := strings.TrimSpace(row.Title)
			if title == "" {
				chars := []rune(id)
				title = strings.ToUpper(provider[:1]) + provider[1:] + " session " + string(chars[:min(8, len(chars))])
			}
			items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": provider, "sessionId": id}, CWD: row.CWD, Title: title, Created: created, Updated: updated})
		}
		if len(items) >= limit || page.NextCursor == "" || cursors[page.NextCursor] {
			break
		}
		cursors[page.NextCursor] = true
		params["cursor"] = page.NextCursor
	}
	return items, false, nil
}

func (b *FixtureProviderProbeBackend) nativeEnvironment(ctx context.Context) ([]string, error) {
	env := os.Environ()
	if b.Shell != nil {
		shell, err := b.Shell.Snapshot(ctx)
		if err != nil {
			return nil, err
		}
		env = append(env, shell...)
	}
	return slices.DeleteFunc(env, func(entry string) bool {
		name, _, _ := strings.Cut(entry, "=")
		switch name {
		case "GODDARD_DAEMON_TOKEN", "GODDARD_AGENT_TOKEN", "GODDARD_RUNTIME_INGRESS", "GODDARD_TASK_ID":
			return true
		}
		return false
	}), nil
}

func startSessionRPC(parent context.Context, binary, cwd string, env []string, args ...string) (*sessionRPCClient, func(), error) {
	ctx, cancel := context.WithCancel(parent)
	cmd := exec.CommandContext(ctx, binary, args...)
	cmd.Dir = cwd
	cmd.Env = env
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	input, err := cmd.StdinPipe()
	if err != nil {
		cancel()
		return nil, nil, err
	}

	output, err := cmd.StdoutPipe()
	if err != nil {
		_ = input.Close()
		cancel()
		return nil, nil, err
	}
	if err := cmd.Start(); err != nil {
		_ = input.Close()
		cancel()
		return nil, nil, err
	}

	lines := make(chan []byte, 1)
	go func() {
		defer close(lines)
		scanner := bufio.NewScanner(output)
		scanner.Buffer(nil, 64<<20)
		defer output.Close()
		stopRead := context.AfterFunc(ctx, func() { _ = output.Close() })
		defer stopRead()
		for scanner.Scan() {
			select {
			case lines <- append([]byte(nil), scanner.Bytes()...):
			case <-ctx.Done():
				return
			}
		}
	}()
	client := sessionRPCClient{ctx: ctx, input: json.NewEncoder(input), lines: lines}

	return &client, func() {
		_ = input.Close()
		timer := time.AfterFunc(time.Second, cancel)
		for range lines {
		}
		_ = cmd.Wait()
		timer.Stop()
		cancel()
	}, nil
}
