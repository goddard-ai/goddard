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
	valid := true
	for scanner.Scan() {
		var msg object
		if json.Unmarshal(scanner.Bytes(), &msg) != nil || msg == nil {
			valid = false
			break
		}
		select {
		case events <- event{native: native, msg: msg}:
		case <-ctx.Done():
			return
		}
	}
	err := errors.New("provider stream closed or invalid")
	if valid && !native && scanner.Err() == nil {
		err = io.EOF
	}
	select {
	case events <- event{native: native, err: err}:
	case <-ctx.Done():
	}
}

type control struct {
	rpcID     any
	method    string
	request   string
	questions []any
}

type modelChange struct {
	id                            any
	nativeID, model, effort, tier string
}

func bridgePreset(args []string) (string, []string) {
	if len(args) >= 6 && args[4] == "--agent-preset" {
		return args[5], append(args[:4:4], args[6:]...)
	}
	return "", args
}

type streamSession struct {
	preset                string
	muse                  *museSession
	oc                    *openCodeSession
	ds                    *deepSeekSession
	cop                   *copilotSession
	pi                    *piSession
	amp                   *ampSession
	transcript            claudesession.Transcript
	lastTitle, checkpoint string
	model, effort         string
	lastAssistantModel    string
	change                *modelChange
	out, child            *json.Encoder
	session               string
	pending               map[string]control
	steers                map[int]any
	prompt                any
	interrupted           bool
	streamed              strings.Builder
	wroteText             bool
}

func (c *streamSession) run(ctx context.Context, stdin io.Reader, binary string, flags []string) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := exec.CommandContext(ctx, binary, flags...)
	if c.pi != nil && !c.pi.omp {
		cmd.Env = append(os.Environ(), "PI_SKIP_VERSION_CHECK=1")
		if c.pi.subagentSpec != "" {
			cmd.Env = append(cmd.Env, "GODDARD_SUBAGENTS="+c.pi.subagentSpec, "GODDARD_PI_BINARY="+binary)
		}
	}
	in, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err = cmd.Start(); err != nil {
		return errors.New("could not start provider")
	}
	defer func() { cancel(); _ = in.Close(); _ = cmd.Wait() }()
	c.child = json.NewEncoder(in)
	if c.cop != nil {
		c.cop.in = in
	}
	events := make(chan event, 32)
	go readMessages(ctx, stdin, false, events)
	if c.ds != nil {
		if err = c.deepSeekConnect(ctx, out, events); err != nil {
			return err
		}
		defer c.ds.close()
	} else if c.cop != nil {
		go readCopilot(ctx, out, events)
	} else {
		go readMessages(ctx, out, true, events)
	}
	return c.loop(ctx, events)
}

func (c *streamSession) loop(ctx context.Context, events <-chan event) error {
	var err error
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
				if c.muse != nil {
					err = c.museMessage(e.msg)
				} else if c.oc != nil {
					err = c.openCodeMessage(e.msg)
				} else if c.ds != nil {
					err = c.deepSeekMessage(e.msg)
				} else if c.cop != nil {
					err = c.copilotMessage(e.msg)
				} else if c.pi != nil {
					err = c.piMessage(e.msg)
				} else if c.amp != nil {
					err = c.ampMessage(e.msg)
				} else {
					err = c.native(e.msg)
				}
			} else if !initialized && e.msg["method"] == "initialize" {
				initialized = true
				err = c.reply(e.msg["id"], object{"protocolVersion": 1, "agentCapabilities": object{"_meta": object{"goddardUserSteer": true}}, "authMethods": []any{}})
			} else if initialized && !opened && e.msg["method"] == "session/new" {
				opened = true
				if c.oc != nil {
					if err = c.openCodeOpen(); err != nil {
						return err
					}
				}
				if c.ds != nil {
					if err = c.deepSeekOpen(); err != nil {
						return err
					}
				}
				if c.muse != nil {
					c.muse.open = e.msg["id"]
					err = c.museInitialize()
				} else if c.cop != nil {
					c.cop.open = e.msg["id"]
					err = c.copilotCall("connect", object{"supportedTaskKinds": []string{"agent", "client", "shell"}})
				} else if c.pi != nil {
					c.pi.open = e.msg["id"]
					err = c.nextPiCommand()
				} else {
					err = c.reply(e.msg["id"], object{"sessionId": c.session, "configOptions": c.options()})
				}
			} else if opened {
				if c.amp != nil && e.msg["method"] == "session/cancel" && c.prompt != nil && obj(e.msg["params"])["sessionId"] == c.session {
					// Amp does not support an in-band interrupt. End the child
					// with the bridge so no running prompt can survive cancel.
					return c.reply(c.prompt, object{"stopReason": "cancelled"})
				}
				err = c.host(e.msg)
			} else {
				return errors.New("invalid provider bridge handshake")
			}
			if err != nil {
				return err
			}
		}
	}
}

func (c *streamSession) options() []object {
	options := []object{}
	for i, id := range []string{"model", "thought_level"} {
		if value := []string{c.model, c.effort}[i]; value != "" {
			options = append(options, object{"id": id, "name": id, "type": "select", "currentValue": value, "options": []object{{"value": value, "name": value}}})
		}
	}
	return options
}

func (c *streamSession) reply(id any, result object) error {
	return c.out.Encode(object{"jsonrpc": "2.0", "id": id, "result": result})
}

// A transport failure leaves delivery unknown. Only a definite refusal
// lets the daemon report rejection while keeping the queued message.
func (c *streamSession) steerReply(id any, accepted any) error {
	return c.reply(id, object{"stopReason": "end_turn", "_meta": object{"goddardSteerAccepted": accepted}})
}

func (c *streamSession) trackSteer(native int, id any) {
	if c.steers == nil {
		c.steers = make(map[int]any)
	}
	c.steers[native] = id
}

func (c *streamSession) finishSteer(native int, response object) error {
	id := c.steers[native]
	delete(c.steers, native)
	if response["error"] != nil {
		return c.steerReply(id, false)
	}
	if _, ok := response["result"]; !ok {
		return c.steerReply(id, nil)
	}
	return c.steerReply(id, true)
}

// Only the original prompt owns stream state and terminal events.
func (c *streamSession) steer(id any, text string) error {
	if c.prompt == nil || c.interrupted {
		return c.steerReply(id, false)
	}
	switch {
	case c.cop != nil:
		if !c.cop.active {
			return c.steerReply(id, false)
		}
		if err := c.copilotCall("session.send", object{"sessionId": c.session, "prompt": text, "mode": "immediate"}); err != nil {
			return err
		}
		c.trackSteer(c.cop.next, id)
		return nil
	case c.muse != nil:
		if !c.muse.started || c.muse.turn == "" || c.muse.queued {
			return c.steerReply(id, false)
		}
		params := c.museInput(text)
		params["expectedTurnId"] = c.muse.turn
		if err := c.museCall("turn/steer", params); err != nil {
			return err
		}
		c.trackSteer(c.muse.next, id)
		return nil
	case c.ds != nil:
		if _, err := c.deepSeekCall("session.prompt", object{"mode": "steer", "content": []object{{"type": "text", "text": text}}}); err != nil {
			return c.steerReply(id, nil)
		}
		return c.steerReply(id, true)
	case c.oc != nil:
		return c.openCodeSteer(id, text)
	}
	var msg object
	if c.pi != nil {
		request, err := wireuuid.New()
		if err != nil {
			return err
		}
		msg = object{"type": "steer", "id": request, "message": text}
	} else {
		msg = object{"type": "user", "message": object{"role": "user", "content": []object{{"type": "text", "text": text}}}}
		if c.amp != nil {
			msg["steer"] = true
		} else {
			msg["parent_tool_use_id"] = nil
		}
	}
	if err := c.child.Encode(msg); err != nil {
		return err
	}
	return c.steerReply(id, true)
}

func (c *streamSession) host(m object) error {
	params := obj(m["params"])
	if m["method"] == nil {
		id := str(m["id"])
		pending, ok := c.pending[id]
		if !ok {
			return nil
		}
		delete(c.pending, id)
		if c.muse != nil {
			return c.museAnswer(pending, obj(m["result"]))
		}
		if c.oc != nil {
			return c.openCodeAnswer(pending, obj(m["result"]))
		}
		if c.ds != nil {
			return c.deepSeekAnswer(pending, obj(m["result"]))
		}
		if c.cop != nil {
			return c.copilotAnswer(pending, obj(m["result"]))
		}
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
		return errors.New("provider session mismatch")
	}
	switch m["method"] {
	case "session/set_model":
		if c.muse != nil {
			return c.museSwitch(m["id"], str(params["modelId"]), str(obj(params["_meta"])["reasoningEffort"]))
		}
		if c.oc != nil {
			return c.openCodeSwitch(m["id"], str(params["modelId"]), str(obj(params["_meta"])["reasoningEffort"]))
		}
		if c.ds != nil {
			if c.prompt != nil || m["id"] == nil {
				return errors.New("invalid DeepSeek switch")
			}
			model, effort := str(params["modelId"]), str(obj(params["_meta"])["reasoningEffort"])
			if model != c.model || effort != c.effort {
				if err := c.deepSeekModel(model, effort); err != nil {
					return err
				}
			}
			return c.reply(m["id"], object{"modelId": model})
		}
		return c.copilotSwitch(m["id"], str(params["modelId"]), str(obj(params["_meta"])["reasoningEffort"]), str(obj(params["_meta"])["contextTier"]))
	case "session/set_config_option":
		if c.muse != nil {
			return errors.New("Muse requires a combined model change")
		}
		if c.oc != nil {
			return errors.New("OpenCode requires a combined model change")
		}
		if c.ds != nil {
			return errors.New("DeepSeek requires a combined model change")
		}
		if c.cop != nil {
			return errors.New("Copilot requires a combined model and effort change")
		}
		if c.pi != nil {
			return c.piChange(m["id"], str(params["configId"]), str(params["value"]))
		}
		if c.amp != nil {
			return errors.New("provider changes require a new session")
		}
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
		meta := obj(params["_meta"])
		compact := meta["goddardCompact"] == true
		if note, ok := meta["goddardUserSteer"]; ok {
			text, ok := note.(string)
			if !ok || compact || len(blocks) != 0 || m["id"] == nil {
				return errors.New("invalid provider steer")
			}
			return c.steer(m["id"], text)
		}
		if compact && (c.oc == nil || len(blocks) != 0) {
			return errors.New("invalid provider compaction")
		}
		if c.change != nil || c.prompt != nil || (c.pi != nil && c.pi.changeID != nil) || m["id"] == nil || !compact && (len(blocks) != 1 || obj(blocks[0])["type"] != "text") {
			return errors.New("invalid provider prompt")
		}
		c.prompt = m["id"]
		c.interrupted = false
		c.streamed.Reset()
		c.wroteText = false
		c.lastAssistantModel = ""
		if c.muse != nil {
			return c.musePrompt(str(obj(blocks[0])["text"]))
		}
		if c.oc != nil {
			c.oc.compacting = compact
			if compact {
				// Admission is asynchronous. Only the session stream settles it.
				_, err := c.openCodePost("/compact", object{"delivery": "steer"})
				return err
			}
			return c.openCodePrompt(str(obj(blocks[0])["text"]))
		}
		if c.ds != nil {
			_, err := c.deepSeekCall("session.prompt", object{"mode": "queue", "content": []object{{"type": "text", "text": obj(blocks[0])["text"]}}})
			if err != nil {
				return c.finishNative("DeepSeek rejected the prompt")
			}
			return nil
		}
		if c.cop != nil {
			return c.copilotPrompt(str(obj(blocks[0])["text"]))
		}
		if c.pi != nil {
			return c.piPrompt(str(obj(blocks[0])["text"]))
		}
		if c.amp != nil {
			return c.child.Encode(object{"type": "user", "message": object{"role": "user", "content": blocks}})
		}
		return c.child.Encode(object{"type": "user", "message": object{"role": "user", "content": []object{{"type": "text", "text": str(obj(blocks[0])["text"])}}}, "parent_tool_use_id": nil})
	case "session/cancel":
		if c.prompt == nil || c.interrupted {
			return nil
		}
		c.interrupted = true
		if c.muse != nil {
			return c.museStop()
		}
		if c.oc != nil {
			_, err := c.openCodePost("/interrupt", nil)
			return err
		}
		if c.ds != nil {
			_, err := c.deepSeekCall("session.cancel", object{})
			return err
		}
		if c.cop != nil {
			return c.copilotCall("session.abort", object{"sessionId": c.session})
		}
		if c.pi != nil {
			return c.child.Encode(object{"type": "abort", "id": "abort-" + c.pi.request})
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		return c.child.Encode(object{"type": "control_request", "request_id": id, "request": object{"subtype": "interrupt"}})
	}
	return errors.New("unsupported provider bridge operation")
}

func (c *streamSession) chunk(kind, text string) error {
	if text == "" {
		return nil
	}
	if kind == "agent_message_chunk" {
		c.wroteText = true
	}
	return c.update(object{"sessionUpdate": kind, "content": object{"type": "text", "text": text}})
}

func (c *streamSession) update(update object) error {
	return c.out.Encode(object{"jsonrpc": "2.0", "method": "session/update", "params": object{"sessionId": c.session, "update": update}})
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
func (c *streamSession) usage(used, size uint64) error {
	if used == 0 && size == 0 {
		return nil
	}
	return c.update(object{"sessionUpdate": "usage_update", "used": used, "size": size})
}

func (c *streamSession) toolCall(b object) error {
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
