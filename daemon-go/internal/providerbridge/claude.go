package providerbridge

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RunClaude starts exactly the executable selected by the host. The parent
// applies the environment scrub and controls the working directory.
func RunClaude(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	choices, args, err := bridgeSubagents(args)
	if err != nil {
		return err
	}
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) {
		return errors.New("invalid Claude bridge launch")
	}
	mode := map[string]string{"ask": "default", "autoAcceptEdits": "acceptEdits", "auto": "auto", "fullAccess": "bypassPermissions"}[args[1]]
	if mode == "" {
		return errors.New("invalid Claude access mode")
	}
	var session string

	sessionFlag := "--session-id"
	if len(args) == 5 {
		sessionFlag = "--resume"
		session, err = wireuuid.Normalize(args[4])
		if err != nil || session != args[4] {
			return errors.New("invalid Claude resume identity")
		}
	} else {
		session, err = wireuuid.New()
	}
	if err != nil {
		return err
	}
	flags := []string{"-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--thinking-display", "summarized", "--replay-user-messages", "--permission-prompt-tool", "stdio", "--permission-mode", mode, sessionFlag, session}
	if mode == "bypassPermissions" {
		flags = append(flags, "--dangerously-skip-permissions")
	}
	if args[2] != "" {
		flags = append(flags, "--model", args[2])
	}
	if args[3] != "" {
		flags = append(flags, "--effort", args[3])
	}
	var instructions []string
	if os.Getenv("GODDARD_RUNTIME_INGRESS") != "" {
		instructions = append(instructions, "Use goddard-agent --help to discover the tools available to this task.")
	}
	if choices != nil {
		agents, hint := choices.Claude()
		flags = append(flags, "--agents", agents)
		instructions = append(instructions, hint)
	}
	if len(instructions) > 0 {
		flags = append(flags, "--append-system-prompt", strings.Join(instructions, "\n\n"))
	}
	c := streamSession{session: session, model: args[2], effort: args[3], out: json.NewEncoder(stdout), pending: make(map[string]control)}
	if sessionFlag == "--resume" {
		_, c.checkpoint, _ = c.transcript.Refresh(session)
	}
	return c.run(ctx, stdin, args[0], flags)
}

func (c *streamSession) controlReply(id string, decision object) error {
	return c.child.Encode(object{"type": "control_response", "response": object{"subtype": "success", "request_id": id, "response": decision}})
}

func (c *streamSession) native(m object) error {
	if id := str(m["session_id"]); id != "" && id != c.session {
		return errors.New("unexpected Claude session")
	}
	if m["type"] == "control_response" && c.change != nil {
		response := obj(m["response"])
		id := str(response["request_id"])
		if id == "" {
			id = str(m["request_id"])
		}
		if id != c.change.nativeID {
			return nil
		}
		if response["subtype"] != "success" {
			return errors.New("Claude rejected model change")
		}
		change := c.change
		c.model = change.model
		c.change = nil
		return c.reply(change.id, object{"configOptions": c.options()})
	}
	if m["type"] == "control_request" {
		return c.request(str(m["request_id"]), obj(m["request"]))
	}
	if c.prompt == nil || str(m["parent_tool_use_id"]) != "" {
		return nil
	}
	switch m["type"] {
	case "user":
		if m["isReplay"] == true {
			for _, value := range list(obj(m["message"])["content"]) {
				if b := obj(value); b["type"] == "text" {
					return c.chunk("user_message_chunk", str(b["text"]))
				}
			}
		}
		if m["isReplay"] != true {
			for _, value := range list(obj(m["message"])["content"]) {
				b := obj(value)
				if b["type"] != "tool_result" || str(b["tool_use_id"]) == "" {
					continue
				}
				status := "completed"
				if b["is_error"] == true {
					status = "failed"
				}
				if err := c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": b["tool_use_id"], "status": status, "rawOutput": b["content"]}); err != nil {
					return err
				}
			}
		}
	case "stream_event":
		e := obj(m["event"])
		if e["type"] == "message_start" {
			c.streamed.Reset()
		}
		if e["type"] == "content_block_delta" {
			delta := obj(e["delta"])
			switch delta["type"] {
			case "text_delta":
				c.streamed.WriteString(str(delta["text"]))
				return c.chunk("agent_message_chunk", str(delta["text"]))
			case "thinking_delta":
				return c.chunk("agent_thought_chunk", str(delta["thinking"]))
			}
		}
	case "assistant":
		message := obj(m["message"])
		if model := str(message["model"]); model != "" {
			c.lastAssistantModel = model
		}
		if err := c.usage(claudeTokens(obj(message["usage"])), 0); err != nil {
			return err
		}
		var snapshot strings.Builder
		for _, v := range list(message["content"]) {
			if b := obj(v); b["type"] == "text" {
				snapshot.WriteString(str(b["text"]))
			}
		}
		// The full assistant message can include a final, unstreamed suffix.
		suffix, matches := strings.CutPrefix(snapshot.String(), c.streamed.String())
		c.streamed.Reset()
		if matches {
			if err := c.chunk("agent_message_chunk", suffix); err != nil {
				return err
			}
		}
		for _, v := range list(message["content"]) {
			b := obj(v)
			if b["type"] == "tool_use" && str(b["id"]) != "" {
				if err := c.toolCall(b); err != nil {
					return err
				}
			}
		}
	case "result":
		if err := c.sessionInfo(); err != nil {
			return err
		}
		if err := c.usage(0, claudeWindow(obj(m["modelUsage"]), c.lastAssistantModel)); err != nil {
			return err
		}
		result := object{"stopReason": "end_turn"}
		if c.interrupted {
			result["stopReason"] = "cancelled"
		} else if m["is_error"] == true || m["subtype"] != "success" {
			detail := str(m["result"])
			if strings.TrimSpace(detail) == "" {
				detail = "Claude failed to complete the turn."
			}
			result["_meta"] = object{"goddardFailure": detail}
		} else if !c.wroteText {
			if err := c.chunk("agent_message_chunk", str(m["result"])); err != nil {
				return err
			}
		}
		id := c.prompt
		c.prompt = nil
		clear(c.pending)
		c.streamed.Reset()
		return c.reply(id, result)
	}
	return nil
}

func (c *streamSession) request(id string, r object) error {
	if id == "" {
		return errors.New("missing Claude control identity")
	}
	for _, p := range c.pending {
		if p.request == id {
			return errors.New("duplicate Claude control identity")
		}
	}
	if c.prompt == nil || c.interrupted || strings.TrimSpace(str(r["tool_name"])) == "" || r["subtype"] != "can_use_tool" || len(c.pending) >= 64 {
		return c.controlReply(id, object{"behavior": "deny", "message": "Tool request unavailable."})
	}
	input := obj(r["input"])
	name := str(r["tool_name"])
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	pending := control{request: id}
	method := "session/request_permission"
	params := object{"sessionId": c.session}
	if name == "AskUserQuestion" {
		pending.questions = list(input["questions"])
		questions := []object{}
		for _, raw := range pending.questions {
			q := obj(raw)
			text := strings.TrimSpace(str(q["question"]))
			if text != "" {
				questions = append(questions, object{"id": text, "prompt": text, "header": q["header"], "options": q["options"], "allowMultiple": q["multiSelect"] == true})
			}
		}
		if len(questions) == 0 {
			return c.controlReply(id, object{"behavior": "deny", "message": "No questions supplied."})
		}
		method = "goddard/ask_question"
		params["questions"] = questions
	} else {
		title := str(r["display_name"])
		if title == "" {
			title = name
		}
		tool := object{"toolCallId": id, "title": title, "rawInput": input}
		if name == "Bash" {
			tool["kind"] = "execute"
		}
		params["toolCall"] = tool
		params["options"] = []object{{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}}
	}
	c.pending[key] = pending
	return c.out.Encode(object{"jsonrpc": "2.0", "id": key, "method": method, "params": params})
}

// A missing or still-flushing transcript must not fail a provider turn.
func (c *streamSession) sessionInfo() error {
	title, checkpoint, err := c.transcript.Refresh(c.session)
	if err != nil {
		return nil
	}
	update := object{"sessionUpdate": "session_info_update"}
	if title != "" && title != c.lastTitle {
		update["title"] = title
		c.lastTitle = title
	}
	if checkpoint != "" && checkpoint != c.checkpoint {
		if id, err := wireuuid.Normalize(checkpoint); err == nil {
			update["_meta"] = object{"claudeSessionId": c.session, "claudeResumeAt": id}
			c.checkpoint = checkpoint
		}
	}
	if len(update) == 1 {
		return nil
	}
	return c.update(update)
}
