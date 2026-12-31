package providerbridge

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type ampSession struct {
	thread    string
	published bool
}

func RunAmp(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	fast := len(args) > 4 && args[len(args)-1] == "--fast"
	if fast {
		args = args[:len(args)-1]
	}
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) || args[1] != "fullAccess" {
		return errors.New("Amp requires a pinned executable and Full Access")
	}
	flags := []string{"--execute", "--no-archive-after-execute", "--stream-json-thinking", "--stream-json-input", "--dangerously-allow-all"}
	var state ampSession
	if len(args) == 5 {
		if !providers.ValidAmpThread(args[4]) {
			return errors.New("invalid Amp thread")
		}
		state.thread = args[4]
		flags = append([]string{"threads", "continue", state.thread}, flags...)
	}
	if args[2] != "" {
		flags = append(flags, "--mode", args[2])
	}
	if args[3] != "" {
		flags = append(flags, "--effort", args[3])
	}
	if fast {
		flags = append(flags, "--fast")
	}
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	c := streamSession{session: id, model: args[2], effort: args[3], out: json.NewEncoder(stdout), amp: &state}
	return c.run(ctx, stdin, args[0], flags)
}

// Amp shares Claude's content blocks. It has no stream permissions or
// success result and can issue many assistant messages in a single turn.
func (c *streamSession) ampMessage(m object) error {
	if m["type"] == "system" && m["subtype"] == "init" {
		id := str(m["session_id"])
		if !providers.ValidAmpThread(id) || (c.amp.thread != "" && id != c.amp.thread) {
			return errors.New("unexpected Amp thread")
		}
		c.amp.thread = id
		return nil
	}
	if c.prompt == nil {
		return nil
	}
	if id := str(m["session_id"]); id != "" && c.amp.thread != "" && id != c.amp.thread {
		return errors.New("Amp thread changed")
	}
	// Amp may initialize before ACP opens the session. Publish the
	// thread only once a turn can carry it through the host journal.
	if !c.amp.published && c.amp.thread != "" {
		if err := c.update(object{"sessionUpdate": "session_info_update", "_meta": object{"ampThreadId": c.amp.thread}}); err != nil {
			return err
		}
		c.amp.published = true
	}
	switch m["type"] {
	case "assistant", "user":
		message := obj(m["message"])
		if m["type"] == "assistant" {
			for _, raw := range list(message["content"]) {
				if b := obj(raw); b["type"] == "thinking" {
					if err := c.chunk("agent_thought_chunk", str(b["thinking"])); err != nil {
						return err
					}
				}
			}
		}
		if err := c.native(object{"type": m["type"], "message": message, "parent_tool_use_id": m["parent_tool_use_id"]}); err != nil {
			return err
		}
		if m["type"] == "assistant" && message["stop_reason"] == "end_turn" && m["parent_tool_use_id"] == nil {
			id := c.prompt
			c.prompt = nil
			return c.reply(id, object{"stopReason": "end_turn"})
		}
	case "system", "result":
		detail := str(m["error"])
		if m["is_error"] == true || detail != "" {
			if detail == "" {
				detail = "Amp reported an error."
			}
			id := c.prompt
			c.prompt = nil
			return c.reply(id, object{"stopReason": "end_turn", "_meta": object{"goddardFailure": detail}})
		}
	}
	return nil
}
