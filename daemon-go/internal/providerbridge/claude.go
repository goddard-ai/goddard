// Package providerbridge translates provider protocols for the stable host.
// A bridge owns no daemon database or listening socket. The runtime host
// supervises its process group and retains the original ACP responders.
package providerbridge

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/claudesession"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type object = map[string]any

func obj(v any) object { m, _ := v.(object); return m }
func str(v any) string { s, _ := v.(string); return s }
func list(v any) []any { a, _ := v.([]any); return a }

type event struct {
	native bool
	msg    object
	err    error
}

func readMessages(ctx context.Context, input io.Reader, native bool, events chan<- event) {
	scanner := bufio.NewScanner(input)
	scanner.Buffer(make([]byte, 64*1024), 8<<20)
	for scanner.Scan() {
		var msg object
		if json.Unmarshal(scanner.Bytes(), &msg) != nil || msg == nil {
			break
		}
		select {
		case events <- event{native: native, msg: msg}:
		case <-ctx.Done():
			return
		}
	}
	err := errors.New("provider stream closed or invalid")
	if !native && scanner.Err() == nil {
		err = io.EOF
	}
	select {
	case events <- event{native: native, err: err}:
	case <-ctx.Done():
	}
}

type control struct {
	request   string
	questions []any
}

type modelChange struct {
	id              any
	nativeID, model string
}

type claude struct {
	transcript            claudesession.Transcript
	lastTitle, checkpoint string
	model, effort         string
	lastAssistantModel    string
	change                *modelChange
	out, child            *json.Encoder
	session               string
	pending               map[string]control
	prompt                any
	interrupted           bool
	streamed              strings.Builder
	wroteText             bool
}

// RunClaude starts exactly the executable selected by the host. The parent
// applies the environment scrub and controls the working directory.
func RunClaude(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) {
		return errors.New("invalid Claude bridge launch")
	}
	mode := map[string]string{"ask": "default", "autoAcceptEdits": "acceptEdits", "auto": "auto", "fullAccess": "bypassPermissions"}[args[1]]
	if mode == "" {
		return errors.New("invalid Claude access mode")
	}
	var session string
	var err error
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
	if os.Getenv("GODDARD_RUNTIME_INGRESS") != "" {
		flags = append(flags, "--append-system-prompt", "Use goddard-agent --help to discover the tools available to this task.")
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := exec.CommandContext(ctx, args[0], flags...)
	in, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err = cmd.Start(); err != nil {
		return errors.New("could not start Claude Code")
	}
	defer func() { cancel(); _ = in.Close(); _ = cmd.Wait() }()
	c := claude{session: session, model: args[2], effort: args[3], out: json.NewEncoder(stdout), child: json.NewEncoder(in), pending: make(map[string]control)}
	if sessionFlag == "--resume" {
		_, c.checkpoint, _ = c.transcript.Refresh(session)
	}
	events := make(chan event, 32)
	go readMessages(ctx, stdin, false, events)
	go readMessages(ctx, out, true, events)
	initialized, opened := false, false
	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case e := <-events:
			if e.err == io.EOF {
				return nil
			}
			if e.err != nil {
				return e.err
			}
			if e.native {
				err = c.native(e.msg)
			} else if !initialized && e.msg["method"] == "initialize" {
				initialized = true
				err = c.reply(e.msg["id"], object{"protocolVersion": 1, "agentCapabilities": object{}, "authMethods": []any{}})
			} else if initialized && !opened && e.msg["method"] == "session/new" {
				opened = true
				err = c.reply(e.msg["id"], object{"sessionId": session, "configOptions": c.options()})
			} else if opened {
				err = c.host(e.msg)
			} else {
				return errors.New("invalid Claude bridge handshake")
			}
			if err != nil {
				return err
			}
		}
	}
}

func (c *claude) options() []object {
	options := []object{}
	for i, id := range []string{"model", "thought_level"} {
		if value := []string{c.model, c.effort}[i]; value != "" {
			options = append(options, object{"id": id, "name": id, "type": "select", "currentValue": value, "options": []object{{"value": value, "name": value}}})
		}
	}
	return options
}

func (c *claude) reply(id any, result object) error {
	return c.out.Encode(object{"jsonrpc": "2.0", "id": id, "result": result})
}

func (c *claude) host(m object) error {
	params := obj(m["params"])
	if m["method"] == nil {
		id := str(m["id"])
		pending, ok := c.pending[id]
		if !ok {
			return nil
		}
		delete(c.pending, id)
		result := obj(m["result"])
		if c.interrupted {
			result = nil
		}
		decision := object{"behavior": "deny", "message": "The user denied this tool call."}
		if pending.questions != nil {
			if answers := obj(result["answers"]); len(answers) > 0 {
				decision = object{"behavior": "allow", "updatedInput": object{"questions": pending.questions, "answers": answers}}
			}
		} else if outcome := obj(result["outcome"]); outcome["outcome"] == "selected" && outcome["optionId"] == "allow" {
			decision = object{"behavior": "allow"}
		}
		return c.controlReply(pending.request, decision)
	}
	if params["sessionId"] != c.session {
		return errors.New("Claude session mismatch")
	}
	switch m["method"] {
	case "session/set_config_option":
		model := str(params["value"])
		if c.change != nil || c.prompt != nil || params["configId"] != "model" || strings.TrimSpace(model) == "" || m["id"] == nil {
			return errors.New("invalid Claude model change")
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		c.change = &modelChange{id: m["id"], nativeID: id, model: model}
		return c.child.Encode(object{"type": "control_request", "request_id": id, "request": object{"subtype": "set_model", "model": model}})
	case "session/prompt":
		blocks := list(params["prompt"])
		if c.change != nil || c.prompt != nil || m["id"] == nil || len(blocks) != 1 || obj(blocks[0])["type"] != "text" {
			return errors.New("invalid Claude prompt")
		}
		c.prompt = m["id"]
		c.interrupted = false
		c.streamed.Reset()
		c.wroteText = false
		c.lastAssistantModel = ""
		return c.child.Encode(object{"type": "user", "message": object{"role": "user", "content": []object{{"type": "text", "text": str(obj(blocks[0])["text"])}}}, "parent_tool_use_id": nil})
	case "session/cancel":
		if c.prompt == nil || c.interrupted {
			return nil
		}
		c.interrupted = true
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		return c.child.Encode(object{"type": "control_request", "request_id": id, "request": object{"subtype": "interrupt"}})
	}
	return errors.New("unsupported Claude bridge operation")
}

func (c *claude) controlReply(id string, decision object) error {
	return c.child.Encode(object{"type": "control_response", "response": object{"subtype": "success", "request_id": id, "response": decision}})
}

func (c *claude) chunk(kind, text string) error {
	if text == "" {
		return nil
	}
	if kind == "agent_message_chunk" {
		c.wroteText = true
	}
	return c.update(object{"sessionUpdate": kind, "content": object{"type": "text", "text": text}})
}

func (c *claude) update(update object) error {
	return c.out.Encode(object{"jsonrpc": "2.0", "method": "session/update", "params": object{"sessionId": c.session, "update": update}})
}

func (c *claude) native(m object) error {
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

func (c *claude) request(id string, r object) error {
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

// Claude reports aggregate usage across iterations. Only the last call
// describes the context that is currently occupied.
func claudeTokens(usage object) uint64 {
	if calls := list(usage["iterations"]); len(calls) > 0 {
		usage = obj(calls[len(calls)-1])
	}
	var used uint64
	for _, key := range []string{"input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"} {
		used += tokenCount(usage[key])
	}
	return used
}

func tokenCount(value any) uint64 {
	n, _ := value.(float64)
	if n <= 0 || n > 1<<53 || float64(uint64(n)) != n {
		return 0
	}
	return uint64(n)
}

func claudeWindow(models object, model string) uint64 {
	if entry := obj(models[model]); model != "" && entry != nil {
		return tokenCount(entry["contextWindow"])
	}
	var largest uint64
	for _, raw := range models {
		entry := obj(raw)
		size := tokenCount(entry["contextWindow"])
		if model != "" && entry["canonicalModel"] == model {
			return size
		}
		largest = max(largest, size)
	}
	return largest
}

// ACP requires both counts. The daemon merges each nonzero value into
// the saved usage, so a later window update preserves the earlier count.
func (c *claude) usage(used, size uint64) error {
	if used == 0 && size == 0 {
		return nil
	}
	return c.update(object{"sessionUpdate": "usage_update", "used": used, "size": size})
}

func (c *claude) toolCall(b object) error {
	title := str(b["name"])
	kind := "other"
	switch title {
	case "Bash":
		kind = "execute"
	case "Read":
		kind = "read"
	case "Write", "Edit", "MultiEdit", "NotebookEdit":
		kind = "edit"
	case "WebFetch":
		kind = "fetch"
	case "WebSearch", "Grep", "Glob":
		kind = "search"
	case "Task", "Agent":
		if description := strings.TrimSpace(str(obj(b["input"])["description"])); description != "" {
			title = description
		}
	case "":
		title = "Tool"
	}
	return c.update(object{"sessionUpdate": "tool_call", "toolCallId": b["id"], "title": title, "kind": kind, "status": "in_progress", "rawInput": b["input"]})
}

// A missing or still-flushing transcript must not fail a provider turn.
func (c *claude) sessionInfo() error {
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
