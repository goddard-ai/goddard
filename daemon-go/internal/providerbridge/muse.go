package providerbridge

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type museSession struct {
	waiting                 bool
	gap                     *museGap
	buffered                []object
	bufferedBytes           int
	stopID                  int
	mode, cursor, turn      string
	resume, queued, started bool
	open                    any
	next, startID           int
	calls                   map[int]string
	items                   map[string]museItem
}
type museItem struct {
	kind string
	size int
}

func RunMuse(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	if len(args) < 4 || len(args) > 6 || !filepath.IsAbs(args[0]) {
		return errors.New("invalid Muse executable")
	}
	mode := map[string]string{"ask": "promptUnmatched", "autoAcceptEdits": "promptUnmatched", "auto": "onRequest", "fullAccess": "allowAll"}[args[1]]
	if mode == "" {
		return errors.New("invalid Muse permission mode")
	}
	id, err := wireuuid.NewV7()
	if err != nil {
		return err
	}
	s := &museSession{mode: mode, calls: map[int]string{}, items: map[string]museItem{}}
	if len(args) > 4 {
		id = args[4]
		if id == "" {
			return errors.New("invalid Muse session")
		}
		s.resume = true
		if len(args) > 5 {
			s.cursor = args[5]
		}
	}
	c := streamSession{muse: s, session: id, model: args[2], effort: args[3], out: json.NewEncoder(stdout), pending: map[string]control{}}
	return c.run(ctx, stdin, args[0], []string{"serve"})
}

func (c *streamSession) museCall(method string, p object) error {
	s := c.muse
	if len(s.calls) >= 128 {
		return errors.New("too many outstanding Muse commands")
	}
	if method == "view/page" {
		p["sessionId"] = c.session
	} else if method != "initialize" {
		id, err := wireuuid.NewV7()
		if err != nil {
			return err
		}
		p["commandId"], p["sessionId"] = id, c.session
	}
	s.next++
	s.calls[s.next] = method
	return c.child.Encode(object{"jsonrpc": "2.0", "id": s.next, "method": method, "params": p})
}

func (c *streamSession) museInitialize() error {
	return c.museCall("initialize", object{"clientInfo": object{"name": "waku", "title": "Goddard", "version": "0.1.0"}, "capabilities": object{"requestedCapabilities": []string{"sessionMcp"}}})
}

func (c *streamSession) museOpen() error {
	if err := c.child.Encode(object{"jsonrpc": "2.0", "method": "initialized", "params": object{}}); err != nil {
		return err
	}
	s := c.muse
	if s.resume {
		p := object{}
		if s.cursor != "" {
			p["cursor"] = s.cursor
		} else {
			p["history"] = "snapshot"
		}
		return c.museCall("session/resume", p)
	}
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	p := object{"workspaceRoot": cwd, "approvalMode": s.mode}
	if c.model != "" {
		p["modelId"] = c.model
	}
	return c.museCall("session/start", p)
}

func (c *streamSession) museSwitch(id any, model, effort string) error {
	if id == nil || model == "" || c.change != nil || c.prompt != nil {
		return errors.New("invalid Muse model change")
	}
	if model == c.model {
		c.effort = effort
		return c.reply(id, object{"modelId": model})
	}
	c.change = &modelChange{id: id, model: model, effort: effort}
	return c.museCall("session/setModel", object{"model": object{"modelId": model}})
}

func (c *streamSession) museInput(text string) object {
	p := object{"input": []object{{"type": "text", "text": text}}}
	switch c.effort {
	case "none", "minimal", "low", "medium", "high", "xhigh", "ultra":
		p["reasoningEffort"] = c.effort
	}
	return p
}

func (c *streamSession) musePrompt(text string) error {
	p := c.museInput(text)
	p["displayText"], p["ifBusy"] = text, "queue"
	s := c.muse
	s.turn, s.started, s.queued = "", false, false
	clear(s.items)
	if err := c.museCall("turn/start", p); err != nil {
		return err
	}
	s.startID = s.next
	s.waiting = true
	return nil
}

func (c *streamSession) museStop() error {
	s := c.muse
	if s.turn == "" {
		return nil
	}
	s.stopID = s.next + 1
	if s.queued {
		return c.museCall("turn/unqueue", object{"turnId": s.turn})
	}
	return c.museCall("turn/interrupt", object{"turnId": s.turn})
}

func (c *streamSession) museStarted() error {
	if c.muse.started {
		return nil
	}
	c.muse.started = true
	c.muse.queued = false
	return c.update(object{"sessionUpdate": "user_message_chunk", "content": object{"type": "text", "text": ""}})
}

func (c *streamSession) museResponse(m object) error {
	s := c.muse
	raw, ok := m["id"].(float64)
	id := int(raw)
	if !ok || float64(id) != raw {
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
	if method == "turn/start" && (id != s.startID || c.prompt == nil) {
		return nil
	}
	if (method == "turn/unqueue" || method == "turn/interrupt") && id != s.stopID {
		return nil
	}
	if m["error"] != nil {
		if method == "turn/start" {
			s.waiting = false
			s.buffered, s.bufferedBytes = nil, 0
			return c.finishNative("Muse rejected the prompt")
		}
		return errors.New("Muse command failed: " + method)
	}
	r := obj(m["result"])
	switch method {
	case "initialize":
		return c.museOpen()
	case "session/start", "session/resume":
		session := obj(r["session"])
		if session["sessionId"] != c.session || s.open == nil {
			return errors.New("Muse session identity not confirmed")
		}
		if s.resume {
			if err := c.museCall("session/setApprovalMode", object{"mode": s.mode}); err != nil {
				return err
			}
			return nil
		}
		return c.museReady()
	case "session/setApprovalMode":
		if c.model != "" {
			return c.museCall("session/setModel", object{"model": object{"modelId": c.model}})
		}
		return c.museReady()
	case "session/setModel":
		if s.open != nil {
			return c.museReady()
		}
		change := c.change
		if change == nil {
			return errors.New("unexpected Muse switch")
		}
		c.model, c.effort, c.change = change.model, change.effort, nil
		return c.reply(change.id, object{"modelId": c.model})
	case "turn/start":
		turn := str(r["turnId"])
		if turn == "" || s.turn != "" && turn != s.turn {
			return errors.New("Muse turn identity not confirmed")
		}
		s.turn = turn
		s.waiting = false
		s.queued = r["disposition"] == "queued" && !s.started
		if c.interrupted {
			if err := c.museStop(); err != nil {
				return err
			}
		} else if !s.queued && (r["disposition"] == "started" || r["startedNewTurn"] == true) {
			if err := c.museStarted(); err != nil {
				return err
			}
		}
		return c.museDrain()
	case "view/page":
		return c.musePage(r)
	case "turn/unqueue":
		if c.interrupted && s.queued && c.prompt != nil {
			return c.finishNative("")
		}
	}
	return nil
}

func (c *streamSession) museReady() error {
	id := c.muse.open
	c.muse.open = nil
	return c.reply(id, object{"sessionId": c.session, "configOptions": c.options()})
}

func (c *streamSession) museMessage(m object) error {
	method := str(m["method"])
	if method == "" {
		return c.museResponse(m)
	}
	p := obj(m["params"])
	if id := m["id"]; id != nil {
		if (method != "approval/request" && method != "userInput/request") || p["sessionId"] != c.session {
			return c.child.Encode(object{"jsonrpc": "2.0", "id": id, "error": object{"code": -32601, "message": "unsupported method", "data": object{"kind": "methodNotFound", "retryable": false}}})
		}
		if err := c.child.Encode(object{"jsonrpc": "2.0", "id": id, "result": object{}}); err != nil {
			return err
		}
	}
	if p["sessionId"] != c.session || c.prompt == nil {
		return nil
	}
	s := c.muse
	if s.waiting || s.gap != nil {
		raw, err := json.Marshal(p)
		if err != nil || len(s.buffered) >= 512 || s.bufferedBytes+len(raw) > 8<<20 {
			return errors.New("Muse event backlog exceeded")
		}
		s.bufferedBytes += len(raw)
		s.buffered = append(s.buffered, object{"method": method, "params": p})
		return nil
	}
	return c.museEvent(method, p)
}

func (c *streamSession) museEvent(method string, p object) error {
	s := c.muse
	if c.prompt == nil || p["sessionId"] != c.session {
		return nil
	}
	turn := str(p["turnId"])
	if turn == "" {
		turn = str(obj(p["item"])["turnId"])
	}
	if turn != "" && turn != s.turn {
		return nil
	}
	switch method {
	case "view/gap":
		if s.gap != nil {
			return errors.New("nested Muse gap")
		}
		s.gap = &museGap{until: str(p["next"])}
		return c.museFetch(str(p["after"]))
	case "turn/started":
		if turn != "" {
			return c.museStarted()
		}
	case "turn/completed", "turn/unqueued", "turn/retracted":
		if turn == "" {
			return nil
		}
		if cursor := str(p["viewCursor"]); cursor != "" {
			if err := c.update(object{"sessionUpdate": "session_info_update", "_meta": object{"museSessionId": c.session, "museViewCursor": cursor}}); err != nil {
				return err
			}
		}
		failure := ""
		if method != "turn/completed" || p["terminal"] != "completed" {
			failure = str(obj(p["error"])["message"])
			if failure == "" {
				failure = str(p["reason"])
			}
			if failure == "" {
				failure = "Muse turn failed"
			}
		}
		return c.finishNative(failure)
	case "item/started", "item/updated", "item/completed", "item/delta":
		return c.museItem(method, p)
	case "session/contextUsage":
		return c.usage(tokenCount(p["usedTokens"]), tokenCount(p["windowTokens"]))
	case "approval/request", "approval/requested", "approval/updated", "userInput/request", "userInput/requested":
		return c.museRequest(method, p)
	case "approval/resolved", "userInput/settled":
		for key, item := range c.pending {
			if item.request == p[item.method+"Id"] {
				delete(c.pending, key)
			}
		}
	}
	return nil
}

func (c *streamSession) museItem(method string, p object) error {
	data := obj(p["item"])
	id := str(data["itemId"])
	if method == "item/delta" {
		id = str(p["itemId"])
	}
	if id == "" {
		return nil
	}
	item, seen := c.muse.items[id]
	if kind := str(data["kind"]); kind != "" {
		item.kind = kind
	}
	if item.kind == "" {
		item.kind = "agentMessage"
	}
	defer func() { c.muse.items[id] = item }()
	kind := "agent_message_chunk"
	switch item.kind {
	case "userMessage":
		return nil
	case "reasoning":
		kind = "agent_thought_chunk"
	case "agentMessage":
	default:
		if !seen {
			title := str(data["toolName"])
			if title == "" {
				title = str(data["fallbackText"])
			}
			if err := c.toolCall(object{"id": id, "name": title, "input": data["input"]}); err != nil {
				return err
			}
		}
		if method == "item/completed" || str(data["status"]) != "" && data["status"] != "inProgress" {
			status := "completed"
			if data["status"] == "failed" {
				status = "failed"
			}
			return c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status, "rawOutput": data["output"]})
		}
		return nil
	}
	if method == "item/delta" {
		field := str(p["field"])
		if field != "" && field != "text" && !(item.kind == "reasoning" && strings.HasPrefix(field, "summary")) {
			return nil
		}
		delta := str(p["delta"])
		item.size += len(delta)
		return c.chunk(kind, delta)
	}
	text := str(data["text"])
	if parts := list(data["summary"]); parts != nil {
		var summary strings.Builder
		for _, part := range parts {
			summary.WriteString(str(part))
		}
		text = summary.String()
	}
	if len(text) <= item.size || !utf8.RuneStart(text[item.size]) {
		return nil
	}
	suffix := text[item.size:]
	item.size = len(text)
	return c.chunk(kind, suffix)
}

func (c *streamSession) museRequest(method string, p object) error {
	category, _, _ := strings.Cut(method, "/")
	id := str(p[category+"Id"])
	if id == "" || c.interrupted {
		return nil
	}
	for key, item := range c.pending {
		if item.method == category && item.request == id {
			if method != "approval/updated" {
				return nil
			}
			delete(c.pending, key)
		}
	}
	if len(c.pending) >= 64 {
		return errors.New("too many Muse requests")
	}
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	item := control{method: category, request: id}
	action := "session/request_permission"
	params := object{"sessionId": c.session}
	if category == "approval" {
		item.rpcID = p["currentRequirementId"]
		item.questions = list(p["availableChoices"])
		var options []object
		for _, choice := range item.questions {
			v := obj(choice)
			choiceID := str(v["choiceId"])
			if choiceID == "" {
				continue
			}
			kind := "reject_once"
			if strings.HasPrefix(str(v["decision"]), "approved") {
				kind = "allow_once"
			}
			label := str(v["label"])
			if label == "" {
				label = choiceID
			}
			options = append(options, object{"optionId": choiceID, "name": label, "kind": kind})
		}
		if len(options) == 0 {
			return errors.New("Muse approval has no choices")
		}
		params["options"] = options
		params["toolCall"] = object{"toolCallId": id, "title": "Allow " + str(p["toolName"]) + "?", "kind": "other", "rawInput": object{"subject": p["subject"], "args": p["rawArgs"]}}
	} else {
		action = "goddard/ask_question"
		var questions []object
		item.questions = list(p["questions"])
		for _, raw := range item.questions {
			q := obj(raw)
			if str(q["id"]) == "" {
				continue
			}
			questions = append(questions, object{"id": q["id"], "header": str(q["header"]), "prompt": q["question"], "options": list(q["options"]), "allowMultiple": obj(q["selection"])["mode"] == "multiple"})
		}
		if len(questions) == 0 {
			return errors.New("empty Muse questions")
		}
		params["questions"] = questions
	}
	c.pending[key] = item
	return c.out.Encode(object{"jsonrpc": "2.0", "id": key, "method": action, "params": params})
}

func (c *streamSession) museAnswer(item control, result object) error {
	if c.interrupted {
		return nil
	}
	if item.method == "approval" {
		outcome := obj(result["outcome"])
		for _, choice := range item.questions {
			id := str(obj(choice)["choiceId"])
			if id != "" && outcome["outcome"] == "selected" && outcome["optionId"] == id {
				return c.museCall("approval/decide", object{"approvalId": item.request, "choiceId": id, "requirementId": item.rpcID})
			}
		}
		return errors.New("invalid Muse approval choice")
	}
	if text, ok := result["clarification"].(string); ok {
		return c.museCall("userInput/clarify", object{"userInputId": item.request, "clarification": object{"format": "text", "content": text}})
	}
	submitted := obj(result["answers"])
	if submitted == nil {
		return c.museCall("userInput/cancel", object{"userInputId": item.request})
	}
	answers := []object{}
	for _, raw := range item.questions {
		q := obj(raw)
		id := str(q["id"])
		value, ok := submitted[id]
		if !ok {
			continue
		}
		answer := object{"questionId": id}
		if len(list(q["options"])) > 0 {
			if obj(q["selection"])["mode"] == "multiple" {
				answer["selectedLabels"] = list(value)
			} else {
				answer["selectedLabel"] = str(value)
			}
		} else {
			text := str(value)
			if parts := list(value); parts != nil {
				var lines []string
				for _, part := range parts {
					lines = append(lines, str(part))
				}
				text = strings.Join(lines, "\n")
			}
			chars := []rune(text)
			answer["freeText"] = string(chars[:min(len(chars), 500)])
		}
		answers = append(answers, answer)
	}
	return c.museCall("userInput/answer", object{"userInputId": item.request, "answers": answers})
}

// Notifications can precede turn/start's result. Wait for the assigned
// turn ID and replay any missing view pages before later live events.
type museGap struct {
	until, after string
	pages        int
}

func (c *streamSession) museDrain() error {
	s := c.muse
	for s.gap == nil && len(s.buffered) != 0 {
		event := s.buffered[0]
		s.buffered[0] = nil
		s.buffered = s.buffered[1:]
		if err := c.museEvent(str(event["method"]), obj(event["params"])); err != nil {
			return err
		}
	}
	if len(s.buffered) == 0 {
		s.buffered = nil
		s.bufferedBytes = 0
	}
	return nil
}

func (c *streamSession) museFetch(cursor string) error {
	gap := c.muse.gap
	if gap.pages >= 32 || gap.pages > 0 && cursor == gap.after {
		return errors.New("Muse view gap did not close")
	}
	gap.pages++
	gap.after = cursor
	p := object{"direction": "forward", "limit": 500}
	if cursor != "" {
		p["cursor"] = cursor
	}
	return c.museCall("view/page", p)
}

func (c *streamSession) musePage(result object) error {
	gap := c.muse.gap
	if gap == nil {
		return errors.New("unexpected Muse page")
	}
	for _, row := range list(result["events"]) {
		event := obj(row)
		params := obj(event["params"])
		if params["sessionId"] != c.session {
			continue
		}
		if gap.until != "" && params["viewCursor"] == gap.until {
			c.muse.gap = nil
			return c.museDrain()
		}
		if err := c.museEvent(str(event["method"]), params); err != nil {
			return err
		}
	}
	if next := str(result["nextCursor"]); next != "" && c.prompt != nil {
		return c.museFetch(next)
	}
	c.muse.gap = nil
	return c.museDrain()
}
