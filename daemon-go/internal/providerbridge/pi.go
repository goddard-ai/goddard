package providerbridge

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type piSession struct {
	subagentSpec           string
	changeID               any
	changeValue            string
	window                 uint64
	resumeID, path         string
	published              bool
	omp                    bool
	open                   any
	setup                  []object
	request, command       string
	started, text, thought bool
	failure                string
	chunks                 piChunks
}

func RunPi(ctx context.Context, provider string, args []string, stdin io.Reader, stdout io.Writer) error {
	choices, args, err := bridgeSubagents(args)
	if err != nil {
		return err
	}
	if (provider != "pi" && provider != "ohMyPi") || (len(args) != 4 && len(args) != 6) || !filepath.IsAbs(args[0]) || args[1] != "fullAccess" {
		return errors.New("invalid Pi launch")
	}
	p := &piSession{omp: provider == "ohMyPi"}
	access := "--approve"
	if p.omp {
		access = "--yolo"
		p.setup = append(p.setup, object{"type": "negotiate_protocol", "protocolVersion": 2})
	}
	p.setup = append(p.setup, object{"type": "get_state"})
	if len(args) == 6 {
		p.resumeID, p.path = args[4], args[5]
		if !piSessionMatches(p.path, p.resumeID) {
			return errors.New("Pi session file does not match the saved task")
		}
		p.setup = append(p.setup, object{"type": "switch_session", "sessionPath": p.path})
	}
	if args[2] != "" {
		command, err := piModelCommand(args[2])
		if err != nil {
			return err
		}
		p.setup = append(p.setup, command)
	}
	if args[3] != "" {
		p.setup = append(p.setup, object{"type": "set_thinking_level", "level": args[3]})
	}
	p.setup = append(p.setup, object{"type": "get_state"})
	c := streamSession{pi: p, model: args[2], effort: args[3], out: json.NewEncoder(stdout)}
	flags := []string{"--mode", "rpc", access}
	if choices != nil {
		if p.omp {
			return errors.New("Oh My Pi does not support named agents")
		}
		dir, err := os.MkdirTemp("", "goddard-pi-extension-*")
		if err != nil {
			return err
		}
		defer os.RemoveAll(dir)
		path := filepath.Join(dir, "subagents.ts")
		if err := os.WriteFile(path, []byte(subagents.PiExtension), 0600); err != nil {
			return err
		}
		flags = append(flags, "--extension", path)
		p.subagentSpec = choices.PiSpec()
	}
	return c.run(ctx, stdin, args[0], flags)
}

func (c *streamSession) nextPiCommand() error {
	p := c.pi
	m := p.setup[0]
	p.setup = p.setup[1:]
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	p.request, p.command = id, str(m["type"])
	m["id"] = id
	return c.child.Encode(m)
}

func (c *streamSession) piPrompt(text string) error {
	p := c.pi
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	p.request, p.command, p.failure = id, "prompt", ""
	p.started, p.text, p.thought = false, false, false
	return c.child.Encode(object{"id": id, "type": "prompt", "message": text})
}

func (c *streamSession) finishPi() error {
	id := c.prompt
	c.prompt = nil
	result := object{"stopReason": "end_turn"}
	if c.interrupted {
		result["stopReason"] = "cancelled"
	} else if c.pi.failure != "" {
		result["_meta"] = object{"goddardFailure": c.pi.failure}
	}
	return c.reply(id, result)
}

func (c *streamSession) piMessage(m object) error {
	p := c.pi
	if p.omp {
		var err error
		m, err = p.chunks.accept(m)
		if err != nil || m == nil {
			return err
		}
	}
	kind := str(m["type"])
	if kind == "response" {
		if m["id"] != p.request || p.request == "" {
			return nil
		}
		if m["command"] != nil && m["command"] != p.command {
			return errors.New("Pi command mismatch")
		}
		if p.open != nil {
			if m["success"] != true || obj(m["data"])["cancelled"] == true {
				return errors.New("Pi initialization failed")
			}
			if len(p.setup) > 0 {
				return c.nextPiCommand()
			}
			state := obj(m["data"])
			c.session = str(state["sessionId"])
			if c.session == "" {
				return errors.New("missing Pi session")
			}
			path := str(state["sessionFile"])
			if p.resumeID != "" && (p.resumeID != c.session || path != p.path) {
				return errors.New("Pi switched to a different session")
			}
			p.window = tokenCount(obj(state["model"])["contextWindow"])
			p.path = path
			id := p.open
			p.request, p.open = "", nil
			return c.reply(id, object{"sessionId": c.session, "configOptions": c.options()})
		}
		if p.changeID != nil {
			if m["success"] != true {
				return errors.New("Pi rejected the configuration change")
			}
			if p.command == "set_model" {
				c.model = p.changeValue
				p.window = tokenCount(obj(m["data"])["contextWindow"])
			} else {
				c.effort = p.changeValue
			}
			id := p.changeID
			p.changeID, p.request, p.changeValue = nil, "", ""
			return c.reply(id, object{"configOptions": c.options()})
		}
		// A command handled locally can acknowledge twice and never
		// start an agent. Only its matching final response settles it.
		if c.prompt != nil && m["success"] == true && obj(m["data"])["agentInvoked"] == false {
			return c.finishPi()
		}
		if c.prompt != nil && m["success"] != true {
			p.failure = str(m["error"])
			if p.failure == "" {
				p.failure = "Pi rejected the prompt."
			}
			return c.finishPi()
		}
		return nil
	}
	if kind == "extension_ui_request" {
		if id := str(m["id"]); id != "" {
			switch m["method"] {
			case "select", "confirm", "input", "editor":
				return c.child.Encode(object{"type": "extension_ui_response", "id": id, "cancelled": true})
			}
		}
		return nil
	}
	if c.prompt == nil {
		return nil
	}
	switch kind {
	case "agent_start", "turn_start":
		p.started = true
		if !p.published && filepath.IsAbs(p.path) && filepath.Ext(p.path) == ".jsonl" {
			p.published = true
			return c.update(object{"sessionUpdate": "session_info_update", "_meta": object{"piSessionId": c.session, "piSessionFile": p.path}})
		}
	case "command_output":
		if text := str(m["text"]); text != "" {
			p.started = true
			return c.chunk("agent_message_chunk", text+"\n\n")
		}
	case "message_start":
		p.text, p.thought = false, false
	case "message_update":
		e := obj(m["assistantMessageEvent"])
		delta := str(e["delta"])
		switch e["type"] {
		case "text_delta":
			p.text = p.text || delta != ""
			return c.chunk("agent_message_chunk", delta)
		case "thinking_delta":
			p.thought = p.thought || delta != ""
			return c.chunk("agent_thought_chunk", delta)
		case "error":
			for _, key := range []string{"error", "errorMessage", "reason"} {
				if detail := str(e[key]); detail != "" {
					p.failure = detail
					break
				}
			}
			if p.failure == "" {
				p.failure = "Pi failed to complete the turn."
			}
		}
	case "message_end":
		msg := obj(m["message"])
		if msg["role"] != "assistant" {
			return nil
		}
		usage := obj(msg["usage"])
		tokens := tokenCount(usage["totalTokens"])
		if tokens == 0 {
			for _, key := range []string{"input", "output", "cacheRead", "cacheWrite"} {
				tokens += tokenCount(usage[key])
			}
		}
		if err := c.usage(tokens, p.window); err != nil {
			return err
		}
		for _, v := range list(msg["content"]) {
			b := obj(v)
			if b["type"] == "text" && !p.text {
				if err := c.chunk("agent_message_chunk", str(b["text"])); err != nil {
					return err
				}
			}
			if b["type"] == "thinking" && !p.thought {
				if err := c.chunk("agent_thought_chunk", str(b["thinking"])); err != nil {
					return err
				}
			}
		}
	case "tool_execution_start", "tool_execution_update", "tool_execution_end":
		id := str(m["toolCallId"])
		if id == "" {
			return errors.New("Pi tool identity missing")
		}
		if kind == "tool_execution_start" {
			return c.toolCall(object{"id": id, "name": m["toolName"], "input": m["args"]})
		}
		status, output := "in_progress", m["partialResult"]
		if kind == "tool_execution_end" {
			status, output = "completed", m["result"]
			if m["isError"] == true {
				status = "failed"
			}
		}
		return c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status, "rawOutput": output})
	case "agent_end", "agent_settled":
		if (kind == "agent_end") == p.omp && m["isTerminal"] != false && (p.started || c.interrupted) {
			return c.finishPi()
		}
	}
	return nil
}

// Oh My Pi v2 frames must arrive consecutively and in order.
type piChunks struct {
	id                string
	next, count, size uint64
	data              []byte
}

func (a *piChunks) accept(m object) (object, error) {
	bad := errors.New("invalid Pi chunk sequence")
	if m["type"] != "rpc_chunk" {
		if a.id != "" {
			return nil, bad
		}
		return m, nil
	}
	id := str(m["chunkId"])
	index, count, size := tokenCount(m["index"]), tokenCount(m["count"]), tokenCount(m["byteLength"])
	if id == "" || m["index"] != float64(index) || index >= count || size > 64<<20 || count > size {
		return nil, bad
	}
	if a.id == "" && index == 0 {
		a.id, a.count, a.size = id, count, size
	}
	if a.id != id || index != a.next || count != a.count || size != a.size {
		return nil, bad
	}
	data, err := base64.StdEncoding.DecodeString(str(m["data"]))
	if err != nil || len(data) == 0 || uint64(len(a.data)+len(data)) > size {
		return nil, bad
	}
	a.data = append(a.data, data...)
	a.next++
	if a.next < count {
		return nil, nil
	}
	var out object
	if uint64(len(a.data)) != size || json.Unmarshal(a.data, &out) != nil || out == nil {
		return nil, bad
	}
	*a = piChunks{}
	return out, nil
}

// Verify the header before asking Pi to load any history. A matching reply
// from get_state is also required after the switch.
func piSessionMatches(path, id string) bool {
	if id == "" || !filepath.IsAbs(path) || filepath.Ext(path) != ".jsonl" {
		return false
	}
	if info, err := os.Stat(path); err != nil || !info.Mode().IsRegular() {
		return false
	}
	file, err := os.Open(path)
	if err != nil {
		return false
	}
	defer file.Close()
	reader := bufio.NewScanner(file)
	reader.Buffer(nil, 1<<20)
	var header struct{ Type, ID string }
	return reader.Scan() && json.Unmarshal(reader.Bytes(), &header) == nil && header.Type == "session" && header.ID == id
}

func piModelCommand(value string) (object, error) {
	vendor, model, ok := strings.Cut(strings.TrimSpace(value), "/")
	if !ok || vendor == "" || model == "" {
		return nil, errors.New("Pi requires provider/model")
	}
	return object{"type": "set_model", "provider": vendor, "modelId": model}, nil
}

func (c *streamSession) piChange(id any, key, value string) error {
	p := c.pi
	if id == nil || p.open != nil || p.changeID != nil || c.prompt != nil || strings.TrimSpace(value) == "" {
		return errors.New("invalid Pi configuration request")
	}
	var command object
	switch key {
	case "model":
		var err error
		command, err = piModelCommand(value)
		if err != nil {
			return err
		}
	case "thought_level":
		command = object{"type": "set_thinking_level", "level": value}
	default:
		return errors.New("unknown Pi configuration option")
	}
	p.changeID, p.changeValue = id, value
	p.setup = append(p.setup, command)
	return c.nextPiCommand()
}
