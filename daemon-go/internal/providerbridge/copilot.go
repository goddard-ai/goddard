package providerbridge

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type copilotSession struct {
	agents   []map[string]any
	tier     string
	resume   string
	sendID   int
	in       io.Writer
	mode     string
	open     any
	next     int
	calls    map[int]string
	active   bool
	streamed map[string]bool
}

func RunCopilot(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	choices, args, err := bridgeSubagents(args)
	if err != nil {
		return err
	}
	preset, args := bridgePreset(args)
	tier := ""
	if len(args) >= 6 && args[4] == "--context-tier" {
		tier = args[5]
		if tier != "default" && tier != "long_context" {
			return errors.New("invalid Copilot context tier")
		}
		args = append(args[:4:4], args[6:]...)
	}
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) {
		return errors.New("invalid Copilot executable")
	}
	switch args[1] {
	case "ask", "auto", "autoAcceptEdits", "fullAccess":
	default:
		return errors.New("invalid Copilot permission mode")
	}
	c := streamSession{preset: preset, cop: &copilotSession{tier: tier, mode: args[1], calls: make(map[int]string)}, pending: make(map[string]control), out: json.NewEncoder(stdout), model: args[2], effort: args[3]}
	if choices != nil {
		c.cop.agents = choices.Copilot()
	}
	if len(args) == 5 {
		id, err := wireuuid.Normalize(args[4])
		if err != nil || id != args[4] {
			return errors.New("invalid Copilot session")
		}
		c.cop.resume = id
	}
	return c.run(ctx, stdin, args[0], []string{"--server", "--stdio", "--no-auto-update"})
}

func readCopilot(ctx context.Context, out io.Reader, events chan<- event) {
	reader := bufio.NewReader(out)
	for {
		body, err := providers.ReadCopilotFrame(reader)
		var m object
		if err != nil || json.Unmarshal(body, &m) != nil || m == nil {
			err = errors.New("Copilot stream closed or invalid")
		}
		select {
		case events <- event{native: true, msg: m, err: err}:
		case <-ctx.Done():
			return
		}
		if err != nil {
			return
		}
	}
}

func (c *streamSession) copilotWrite(m object) error {
	m["jsonrpc"] = "2.0"
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	_, err = c.cop.in.Write(providers.CopilotFrame(body))
	return err
}

func (c *streamSession) copilotCall(method string, params object) error {
	s := c.cop
	if len(s.calls) >= 128 {
		return errors.New("too many outstanding Copilot calls")
	}
	s.next++
	s.calls[s.next] = method
	return c.copilotWrite(object{"id": s.next, "method": method, "params": params})
}

func (c *streamSession) copilotOpen() error {
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	params := object{"clientName": "Goddard", "workingDirectory": cwd, "streaming": true, "requestPermission": true, "requestUserInput": true, "requestExitPlanMode": true}
	if c.cop.agents != nil {
		params["customAgents"] = c.cop.agents
	}
	if c.cop.tier != "" {
		params["contextTier"] = c.cop.tier
	}
	if c.preset != "" {
		params["agent"] = c.preset
	}
	if c.model != "" {
		params["model"] = c.model
	}
	if c.effort != "" {
		params["reasoningEffort"] = c.effort
	}
	if os.Getenv("GODDARD_RUNTIME_INGRESS") != "" {
		params["systemMessage"] = object{"mode": "append", "content": "Use goddard-agent --help to discover the tools available to this task."}
	}
	if c.cop.resume != "" {
		params["sessionId"] = c.cop.resume
		return c.copilotCall("session.resume", params)
	}
	return c.copilotCall("session.create", params)
}

func (c *streamSession) copilotPrompt(text string) error {
	c.cop.active = false
	c.cop.sendID = c.cop.next + 1
	c.cop.streamed = make(map[string]bool)
	return c.copilotCall("session.send", object{"sessionId": c.session, "prompt": text})
}

func (c *streamSession) copilotFinish(failure string) error {
	c.cop.active = false
	return c.finishNative(failure)
}

func (c *streamSession) finishNative(failure string) error {
	id := c.prompt
	c.prompt = nil
	clear(c.pending)
	result := object{"stopReason": "end_turn"}
	if c.interrupted {
		result["stopReason"] = "cancelled"
	} else if failure != "" {
		result["_meta"] = object{"goddardFailure": failure}
	}
	return c.reply(id, result)
}

func (c *streamSession) copilotSwitch(id any, model, effort, tier string) error {
	if c.cop == nil || id == nil || model == "" || c.change != nil || c.prompt != nil {
		return errors.New("invalid Copilot model change")
	}
	// Creation and resume already sent the launch settings.
	if model == c.model && effort == c.effort && tier == c.cop.tier {
		return c.reply(id, object{"modelId": model})
	}
	params := object{"sessionId": c.session, "modelId": model, "requireAvailable": true}
	if effort != "" {
		params["reasoningEffort"] = effort
	}
	if tier != "" {
		params["contextTier"] = tier
	} else if c.cop.tier != "" {
		params["contextTier"] = "default"
	}
	c.change = &modelChange{id: id, model: model, effort: effort, tier: tier}
	return c.copilotCall("session.model.switchTo", params)
}

func (c *streamSession) copilotResponse(m object) error {
	s := c.cop
	rawID, numeric := m["id"].(float64)
	id := int(rawID)
	if !numeric || float64(id) != rawID {
		return nil
	}
	method, ok := s.calls[id]
	if !ok {
		return nil
	}
	delete(s.calls, id)
	if _, ok := c.steers[id]; ok {
		return c.finishSteer(id, m)
	}
	if method == "session.send" && (id != s.sendID || c.prompt == nil) {
		return nil
	}
	if m["error"] != nil {
		if method == "connect" && obj(m["error"])["code"] == float64(-32601) {
			return c.copilotCall("ping", object{})
		}
		if method == "session.send" && c.prompt != nil {
			detail := str(obj(m["error"])["message"])
			if detail == "" {
				detail = "Copilot rejected the prompt."
			}
			return c.copilotFinish(detail)
		}
		return errors.New("Copilot RPC failed")
	}
	result := obj(m["result"])
	switch method {
	case "session.model.switchTo":
		change := c.change
		model := str(result["modelId"])
		status := result["status"]
		if change == nil || model == "" || (model != change.model && change.model != "auto") ||
			(result["deferred"] != nil && result["deferred"] != false) || result["confirmation"] != nil ||
			(status != nil && status != "completed" && status != "applied" && status != "unchanged") {
			return errors.New("Copilot model settings deferred or unconfirmed")
		}
		expected := change.tier
		if expected == "" && c.cop.tier != "" {
			expected = "default"
		}
		if actual := obj(result["modelState"])["contextTier"]; expected != "" && actual != nil && actual != expected {
			return errors.New("Copilot confirmed a different context tier")
		}
		c.cop.tier = change.tier
		c.model, c.effort, c.change = change.model, change.effort, nil
		return c.reply(change.id, object{"modelId": c.model, "reasoningEffort": c.effort})
	case "connect", "ping":
		if result == nil || (method == "connect" && (result["ok"] != true || result["protocolVersion"] == nil)) || (result["protocolVersion"] != nil && tokenCount(result["protocolVersion"]) != 3) {
			return errors.New("unsupported Copilot protocol")
		}
		return c.copilotOpen()
	case "session.create", "session.resume":
		c.session = str(result["sessionId"])
		if c.session == "" || s.open == nil || (s.resume != "" && s.resume != c.session) {
			return errors.New("invalid Copilot session")
		}
		open := s.open
		s.open = nil
		return c.reply(open, object{"sessionId": c.session, "configOptions": c.options()})
	}
	return nil
}

func (c *streamSession) copilotMessage(m object) error {
	if m["method"] == nil {
		return c.copilotResponse(m)
	}
	params := obj(m["params"])
	if c.session == "" || params["sessionId"] != c.session {
		if m["id"] != nil {
			return c.copilotWrite(object{"id": m["id"], "error": object{"code": -32602, "message": "session unavailable"}})
		}
		return nil
	}
	if m["id"] != nil {
		switch m["method"] {
		case "userInput.request", "exitPlanMode.request":
			return c.copilotRequest(str(m["method"]), m["id"], params)
		default:
			return c.copilotWrite(object{"id": m["id"], "error": object{"code": -32601, "message": "unsupported method"}})
		}
	}
	if m["method"] != "session.event" {
		return nil
	}
	e := obj(params["event"])
	d := obj(e["data"])
	if e["type"] == "permission.requested" {
		return c.copilotRequest("permission", nil, d)
	}
	if c.prompt == nil || e["agentId"] != nil {
		return nil
	}
	switch e["type"] {
	case "assistant.turn_start":
		if !c.cop.active {
			c.cop.active = true
			// Confirm native acceptance even if the first action is a question.
			return c.update(object{"sessionUpdate": "user_message_chunk", "content": object{"type": "text", "text": ""}})
		}
	case "assistant.message_delta":
		c.cop.streamed[str(d["messageId"])] = true
		return c.chunk("agent_message_chunk", str(d["deltaContent"]))
	case "assistant.message":
		if !c.cop.streamed[str(d["messageId"])] {
			return c.chunk("agent_message_chunk", str(d["content"]))
		}
	case "assistant.reasoning_delta":
		return c.chunk("agent_thought_chunk", str(d["deltaContent"]))
	case "session.usage_info":
		return c.usage(tokenCount(d["currentTokens"]), tokenCount(d["tokenLimit"]))
	case "session.title_changed":
		return c.update(object{"sessionUpdate": "session_info_update", "title": d["title"]})
	case "tool.execution_start":
		return c.toolCall(object{"id": d["toolCallId"], "name": d["toolName"], "input": d["arguments"]})
	case "tool.execution_complete":
		status, output := "completed", obj(d["result"])["content"]
		if d["success"] == false {
			status, output = "failed", obj(d["error"])["message"]
		}
		return c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": d["toolCallId"], "status": status, "rawOutput": output})
	case "session.error":
		if d["errorType"] == "model_call" {
			return nil
		}
		detail := str(d["message"])
		if detail == "" {
			detail = "Copilot session error."
		}
		return c.copilotFinish(detail)
	case "session.idle":
		if c.cop.active || c.interrupted {
			if d["aborted"] == true {
				return c.copilotFinish("Copilot aborted the turn.")
			}
			return c.copilotFinish("")
		}
	}
	return nil
}

func (c *streamSession) copilotRequest(method string, id any, data object) error {
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	pending := control{request: key, rpcID: id, method: method}
	params := object{"sessionId": c.session}
	action := "session/request_permission"
	if method == "userInput.request" {
		action = "goddard/ask_question"
		options := []object{}
		for _, label := range list(data["choices"]) {
			if str(label) != "" {
				options = append(options, object{"label": label})
			}
		}
		params["questions"] = []object{{"id": "answer", "header": "Question", "prompt": data["question"], "options": options}}
	} else {
		title := str(data["summary"])
		input := data
		kind := "other"
		if method == "permission" {
			pending.request = str(data["requestId"])
			if pending.request == "" {
				return errors.New("missing Copilot permission ID")
			}
			for _, existing := range c.pending {
				if existing.method == method && existing.request == pending.request {
					return nil
				}
			}
			if request := obj(data["permissionRequest"]); request != nil {
				input = request
			}
			if input["kind"] == "shell" {
				kind = "execute"
			}
			for _, field := range []string{"command", "path", "url", "toolName", "kind"} {
				if title = str(input[field]); title != "" {
					break
				}
			}
			// Managed approvals must bypass even the generic read-only
			// command resolver. Malformed flags also require a decision.
			managed := false
			for _, source := range []object{data, input} {
				if flag, ok := source["managedApprovalRequired"]; ok && flag != false {
					managed = true
				}
			}
			if managed {
				kind = "other"
			}
			if c.prompt != nil && !c.interrupted && !managed && (c.cop.mode == "fullAccess" || c.cop.mode == "autoAcceptEdits") {
				return c.copilotPermission(pending.request, "approve-once")
			}
		}
		if title == "" {
			title = "Copilot permission"
		}
		params["toolCall"] = object{"toolCallId": pending.request, "title": title, "kind": kind, "rawInput": input}
		params["options"] = []object{{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}}
	}
	if c.prompt == nil || c.interrupted || len(c.pending) >= 64 {
		return c.copilotAnswer(pending, nil)
	}
	c.pending[key] = pending
	return c.out.Encode(object{"jsonrpc": "2.0", "id": key, "method": action, "params": params})
}

func (c *streamSession) copilotPermission(id, kind string) error {
	return c.copilotCall("session.permissions.handlePendingPermissionRequest", object{"sessionId": c.session, "requestId": id, "result": object{"kind": kind}})
}

func (c *streamSession) copilotAnswer(pending control, result object) error {
	if c.interrupted {
		result = nil
	}
	outcome := obj(result["outcome"])
	approved := outcome["outcome"] == "selected" && outcome["optionId"] == "allow"
	switch pending.method {
	case "permission":
		kind := "reject"
		if approved {
			kind = "approve-once"
		}
		return c.copilotPermission(pending.request, kind)
	case "userInput.request":
		reply := object{"noResponse": true}
		if answer := str(obj(result["answers"])["answer"]); answer != "" {
			reply = object{"answer": answer, "wasFreeform": true}
		}
		return c.copilotWrite(object{"id": pending.rpcID, "result": reply})
	default:
		return c.copilotWrite(object{"id": pending.rpcID, "result": object{"approved": approved}})
	}
}
