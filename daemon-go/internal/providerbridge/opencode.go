package providerbridge

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type openCodeSession struct {
	mcp        storage.MCPLaunch
	named      bool
	hintPath   string
	detach     func()
	client     *providers.OpenCodeClient
	mode       string
	resume     bool
	compacting bool
}

func newOpenCodeID() (string, error) {
	const alphabet = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
	suffix := make([]byte, 14)
	if _, err := rand.Read(suffix); err != nil {
		return "", err
	}
	for i, b := range suffix {
		suffix[i] = alphabet[int(b)%len(alphabet)]
	}
	// Each bridge creates at most one session. The low twelve bits are
	// OpenCode's per-process counter within this millisecond.
	stamp := ^(uint64(time.Now().UnixMilli())*4096 + 1) & 0xffffffffffff
	return fmt.Sprintf("ses_%012x%s", stamp, suffix), nil
}

func RunOpenCode(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	mcp, args, err := bridgeMCP(args, stdin)
	if err != nil {
		return err
	}
	if len(mcp.Stdio) > 0 {
		return errors.New("OpenCode requires HTTP integrations")
	}
	choices, args, err := bridgeSubagents(args)
	if err != nil {
		return err
	}
	preset, args := bridgePreset(args)
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) {
		return errors.New("invalid OpenCode executable")
	}
	switch args[1] {
	case "ask", "auto", "autoAcceptEdits", "fullAccess":
	default:
		return errors.New("invalid OpenCode mode")
	}
	id, err := newOpenCodeID()
	if err != nil {
		return err
	}
	if len(args) == 5 {
		id = args[4]
		if !providers.ValidOpenCodeSession(id) {
			return errors.New("invalid OpenCode session")
		}
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	client := providers.AttachOpenCode(ctx)
	if client == nil {
		return errors.New("no verified OpenCode service")
	}
	defer client.Close()
	c := streamSession{preset: preset, session: id, model: args[2], effort: args[3], pending: map[string]control{}, out: json.NewEncoder(stdout), oc: &openCodeSession{mcp: mcp, named: choices != nil, client: client, mode: args[1], resume: len(args) == 5}}
	// The shared service may publish events before the create request returns.
	// Wait for server.connected, and never forward other sessions to ACP.
	events := make(chan event, 32)
	go readOpenCode(ctx, client, id, events)
	select {
	case e := <-events:
		if e.err != nil {
			return e.err
		}
		if e.msg["type"] != "server.connected" {
			return errors.New("invalid OpenCode handshake")
		}
	case <-ctx.Done():
		return ctx.Err()
	case <-time.After(10 * time.Second):
		return errors.New("OpenCode subscription timeout")
	}
	go readMessages(ctx, stdin, false, events)
	defer func() {
		if c.oc.hintPath != "" {
			_, _ = c.openCodeRequest(http.MethodDelete, c.oc.hintPath, nil)
		}
		if c.oc.detach != nil {
			c.oc.detach()
		}
	}()
	return c.loop(ctx, events)
}

func readOpenCode(ctx context.Context, client *providers.OpenCodeClient, session string, events chan<- event) {
	defer func() {
		select {
		case events <- event{err: errors.New("OpenCode stream disconnected")}:
		case <-ctx.Done():
		}
	}()
	body, err := client.Events(ctx)
	if err != nil {
		return
	}
	defer body.Close()
	scanner := bufio.NewScanner(body)
	scanner.Buffer(make([]byte, 4096), 8<<20)
	for scanner.Scan() {
		data, ok := strings.CutPrefix(scanner.Text(), "data:")
		if !ok {
			continue
		}
		var m object
		if json.Unmarshal([]byte(data), &m) != nil || str(m["id"]) == "" {
			continue
		}
		kind := str(m["type"])
		if strings.HasPrefix(kind, "tui.") {
			continue
		}
		payload := obj(m["data"])
		if kind == "form.created" {
			payload = obj(payload["form"])
		}
		if kind != "server.connected" && payload["sessionID"] != session {
			continue
		}
		select {
		case events <- event{native: true, msg: m}:
		case <-ctx.Done():
			return
		}
	}
}

func openCodeModel(model, effort string) object {
	provider, id, ok := strings.Cut(model, "/")
	if !ok || provider == "" || id == "" {
		return nil
	}
	if effort == "" {
		effort = "default"
	}
	return object{"providerID": provider, "id": id, "variant": effort}
}

func (c *streamSession) openCodeRequest(method, path string, params object) (object, error) {
	var body []byte
	if params != nil {
		var err error
		body, err = json.Marshal(params)
		if err != nil {
			return nil, err
		}
	}
	raw, ok := c.oc.client.Request(method, path, body, 4<<20)
	if !ok {
		return nil, errors.New("OpenCode request failed")
	}
	var result object
	if json.Unmarshal(raw, &result) != nil {
		return nil, errors.New("invalid OpenCode reply")
	}
	return result, nil
}

func (c *streamSession) openCodePost(suffix string, p object) (object, error) {
	return c.openCodeRequest(http.MethodPost, "/api/session/"+c.session+suffix, p)
}

func (c *streamSession) openCodeOpen() error {
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	cwd, err = filepath.EvalSymlinks(cwd)
	if err != nil {
		return err
	}
	model := openCodeModel(c.model, c.effort)
	if c.model != "" && model == nil {
		return errors.New("invalid OpenCode model")
	}
	agent := "build"
	var delegates []string
	if c.preset != "" {
		agent = c.preset
	}
	if c.oc.named || c.preset != "" {
		if raw, ok := c.oc.client.Request(http.MethodGet, "/api/agent?"+url.Values{"location[directory]": {cwd}}.Encode(), nil, 4<<20); ok {
			var catalog struct{ Data []json.RawMessage }
			if presets, names, valid := providers.ParseOpenCodeAgents(raw); valid && json.Unmarshal(raw, &catalog) == nil && len(catalog.Data) > 0 {
				delegates = names
				agent = "build"
				for _, preset := range presets {
					if preset.ID == c.preset {
						agent = c.preset
						break
					}
				}
			}
		}
	}
	var result object
	if c.oc.resume {
		result, err = c.openCodeRequest(http.MethodGet, "/api/session/"+c.session, nil)
	} else {
		params := object{"id": c.session, "agent": agent, "location": object{"directory": cwd}}
		if model != nil {
			params["model"] = model
		}
		result, err = c.openCodeRequest(http.MethodPost, "/api/session", params)
	}
	data := obj(result["data"])
	if err != nil || data["id"] != c.session || obj(data["location"])["directory"] != cwd {
		return errors.New("OpenCode workspace or session not confirmed")
	}
	if c.oc.resume && c.preset != "" && data["agent"] != agent {
		if _, err = c.openCodePost("/agent", object{"agent": agent}); err != nil {
			return err
		}
	}
	if c.oc.resume && model != nil {
		_, err = c.openCodePost("/model", object{"model": model})
	}
	if err != nil {
		return err
	}
	c.registerOpenCodeMCP(cwd)
	if err := c.openCodeAgent(); err != nil {
		return err
	}
	if c.oc.named {
		// A retiring bridge must never delete its replacement's instructions.
		key, err := wireuuid.New()
		if err != nil {
			return err
		}
		path := "/api/experimental/session/" + c.session + "/instructions/entries/goddard-subagents-" + key
		if _, err := c.openCodeRequest(http.MethodPut, path, object{"value": subagents.OpenCodeHint(delegates)}); err == nil {
			c.oc.hintPath = path
		}
	}
	return nil
}

func (c *streamSession) openCodeSwitch(id any, model, effort string) error {
	ref := openCodeModel(model, effort)
	if c.prompt != nil || id == nil || ref == nil {
		return errors.New("invalid OpenCode model switch")
	}
	if c.model != model || c.effort != effort {
		if _, err := c.openCodePost("/model", object{"model": ref}); err != nil {
			return err
		}
		c.model, c.effort = model, effort
	}
	return c.reply(id, object{"modelId": model})
}

func (c *streamSession) openCodeSteer(id any, text string) error {
	if c.oc.compacting {
		return c.steerReply(id, false)
	}
	response, err := c.openCodePost("/prompt", object{"text": text, "delivery": "steer"})
	if err != nil {
		return c.steerReply(id, nil)
	}
	if response["data"] != nil {
		inbox := obj(response["data"])
		key := str(inbox["id"])
		if inbox["sessionID"] != c.session || key == "" || key == "." || key == ".." {
			return c.steerReply(id, nil)
		}
		if inbox["delivery"] != "steer" {
			path := "/api/session/" + c.session + "/inbox/" + url.PathEscape(key)
			if _, ok := c.oc.client.Request(http.MethodPatch, path, []byte(`{"delivery":"steer"}`), 4<<20); !ok {
				return c.steerReply(id, nil)
			}
		}
	}
	return c.steerReply(id, true)
}

func (c *streamSession) openCodePrompt(prompt string) error {
	response, err := c.openCodePost("/prompt", object{"text": prompt})
	inbox := obj(response["data"])
	if err != nil || inbox["sessionID"] != c.session || str(inbox["id"]) == "" {
		return errors.New("OpenCode prompt delivery unconfirmed")
	}
	return nil
}

func (c *streamSession) openCodeMessage(msg object) error {
	if c.prompt == nil {
		return nil
	}
	d := obj(msg["data"])
	kind := str(msg["type"])
	if strings.HasPrefix(kind, "session.compaction.") {
		return c.openCodeCompaction(kind, d)
	}
	if c.oc.compacting && !(c.interrupted && kind == "session.execution.interrupted") {
		return nil
	}
	switch kind {
	case "session.execution.started":
		return c.update(object{"sessionUpdate": "user_message_chunk", "content": object{"type": "text", "text": ""}})
	case "session.text.delta":
		return c.chunk("agent_message_chunk", str(d["delta"]))
	case "session.reasoning.delta":
		return c.chunk("agent_thought_chunk", str(d["delta"]))
	case "session.execution.succeeded":
		return c.finishNative("")
	case "session.execution.failed":
		detail := str(obj(d["error"])["message"])
		if detail == "" {
			detail = "OpenCode execution failed"
		}
		return c.finishNative(detail)
	case "session.execution.interrupted":
		if d["reason"] != "shutdown" {
			return c.finishNative("OpenCode execution interrupted")
		}
	case "session.step.ended":
		t := obj(d["tokens"])
		cache := obj(t["cache"])
		return c.usage(tokenCount(t["input"])+tokenCount(t["output"])+tokenCount(t["reasoning"])+tokenCount(cache["read"])+tokenCount(cache["write"]), 0)
	case "session.tool.input.started":
		if str(d["id"]) != "" {
			return c.toolCall(object{"id": d["id"], "name": d["name"]})
		}
	case "session.tool.success", "session.tool.failed":
		status := "completed"
		if kind == "session.tool.failed" {
			status = "failed"
		}
		if str(d["id"]) != "" {
			return c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": d["id"], "status": status, "rawOutput": d["output"]})
		}
	case "permission.asked":
		return c.openCodeRequestInput("permission", d)
	case "form.created":
		return c.openCodeRequestInput("form", obj(d["form"]))
	case "permission.replied", "permission.rejected", "form.replied", "form.cancelled":
		method, _, _ := strings.Cut(kind, ".")
		id := str(d["requestID"])
		if id == "" {
			id = str(d["id"])
		}
		for key, item := range c.pending {
			if item.method == method && item.request == id {
				delete(c.pending, key)
			}
		}
	}
	return nil
}

func (c *streamSession) openCodeRequestInput(method string, d object) error {
	id := str(d["id"])
	if id == "" || id == "." || id == ".." || c.interrupted {
		return nil
	}
	for _, item := range c.pending {
		if item.method == method && item.request == id {
			return nil
		}
	}
	if len(c.pending) >= 64 {
		return errors.New("too many OpenCode requests")
	}
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	item := control{method: method, request: id}
	params := object{"sessionId": c.session}
	action := "session/request_permission"
	if method == "permission" {
		op := str(d["action"])
		if c.oc.mode == "fullAccess" || c.oc.mode == "autoAcceptEdits" && (op == "edit" || op == "write" || op == "patch") {
			return c.openCodeAnswer(item, object{"outcome": object{"outcome": "selected", "optionId": "allow"}})
		}
		params["toolCall"] = object{"toolCallId": id, "title": "Allow " + op + "?", "kind": "other", "rawInput": object{"action": op, "resources": d["resources"]}}
		params["options"] = []object{{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}}
	} else {
		action = "goddard/ask_question"
		var questions []object
		for _, field := range list(d["fields"]) {
			f := obj(field)
			name := str(f["key"])
			if name == "" {
				continue
			}
			header := str(f["title"])
			if header == "" {
				header = name
			}
			prompt := str(d["title"])
			if prompt == "" {
				prompt = header
			}
			if f["type"] == "external" {
				prompt = str(f["url"])
			}
			questions = append(questions, object{"id": name, "header": header, "prompt": prompt, "options": list(f["options"]), "allowMultiple": f["type"] == "multiselect"})
			item.questions = append(item.questions, field)
		}
		if len(questions) == 0 {
			return errors.New("empty OpenCode form")
		}
		params["questions"] = questions
	}
	c.pending[key] = item
	return c.out.Encode(object{"jsonrpc": "2.0", "id": key, "method": action, "params": params})
}

func (c *streamSession) openCodeAnswer(item control, result object) error {
	path := "/" + item.method + "/" + url.PathEscape(item.request) + "/reply"
	params := object{}
	if item.method == "permission" {
		params["decision"] = "reject"
		outcome := obj(result["outcome"])
		if !c.interrupted && outcome["outcome"] == "selected" && outcome["optionId"] == "allow" {
			params["decision"] = "once"
		}
	} else {
		if c.interrupted || result["answers"] == nil {
			return nil
		}
		params["answer"] = openCodeFormAnswer(item.questions, obj(result["answers"]))
	}
	_, err := c.openCodePost(path, params)
	return err
}

func openCodeFormAnswer(fields []any, answers object) object {
	result := object{}
	for _, raw := range fields {
		f := obj(raw)
		id := str(f["key"])
		value, ok := answers[id]
		if !ok {
			continue
		}
		resolve := func(v string) string {
			for _, choice := range list(f["options"]) {
				if obj(choice)["label"] == v {
					return str(obj(choice)["value"])
				}
			}
			return v
		}
		text := str(value)
		switch f["type"] {
		case "multiselect":
			values := []string{}
			for _, v := range list(value) {
				values = append(values, resolve(str(v)))
			}
			result[id] = values
		case "boolean":
			result[id] = text == "true" || text == "1" || text == "yes"
		case "number", "integer":
			result[id] = text
			if n, err := strconv.ParseFloat(text, 64); err == nil && !math.IsNaN(n) && !math.IsInf(n, 0) {
				result[id] = n
			}
		default:
			result[id] = resolve(text)
		}
	}
	return result
}

// A shared service cannot inherit task-specific environment variables.
// Only a private launcher sees the descriptor path. Each attachment has a
// distinct instruction key so a retiring bridge cannot remove its successor.
func (c *streamSession) openCodeAgent() error {
	ingress := os.Getenv("GODDARD_RUNTIME_INGRESS")
	if ingress == "" {
		return nil
	}
	paths := filepath.SplitList(os.Getenv("PATH"))
	if len(paths) == 0 || !filepath.IsAbs(paths[0]) || !filepath.IsAbs(ingress) {
		return errors.New("invalid OpenCode agent paths")
	}
	helper := filepath.Join(paths[0], "goddard-agent")
	if info, err := os.Stat(helper); err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
		return errors.New("missing task agent helper")
	}
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	dir, err := os.MkdirTemp("", "goddard-opencode-agent-")
	if err != nil {
		return err
	}
	launcher := filepath.Join(dir, "goddard-agent")
	cleanup := func() { _ = os.Remove(launcher); _ = os.Remove(dir) }
	quote := func(value string) string { return "'" + strings.ReplaceAll(value, "'", "'\\''") + "'" }
	var script strings.Builder
	script.WriteString("#!/bin/sh\nunset GODDARD_DAEMON_TOKEN GODDARD_AGENT_TOKEN GODDARD_PARENT_TASK_ID GODDARD_RESOURCE_RESERVATION\n")
	for _, name := range []string{"GODDARD_RUNTIME_INGRESS", "GODDARD_TASK_ID", "GODDARD_PARENT_TASK_ID", "GODDARD_RESOURCE_RESERVATION"} {
		if value := os.Getenv(name); value != "" {
			fmt.Fprintf(&script, "export %s=%s\n", name, quote(value))
		}
	}
	fmt.Fprintf(&script, "exec %s \"$@\"\n", quote(helper))
	if err = os.WriteFile(launcher, []byte(script.String()), 0700); err != nil {
		cleanup()
		return err
	}
	path := "/api/experimental/session/" + c.session + "/instructions/entries/goddard-agent-" + key
	_, err = c.openCodeRequest(http.MethodPut, path, object{"value": "For this task, run " + quote(launcher) + " --help and use this absolute path for goddard-agent commands."})
	if err != nil {
		cleanup()
		return err
	}
	c.oc.detach = func() {
		cleanup()
		_, _ = c.openCodeRequest(http.MethodDelete, path, nil)
	}
	return nil
}

// Compaction has no assistant message or execution boundary of its own.
// Automatic compaction updates the card but leaves the calling turn open.
func (c *streamSession) openCodeCompaction(kind string, d object) error {
	id := "compaction:" + c.session
	update := object{"sessionUpdate": "tool_call_update", "toolCallId": id}
	var failure string
	switch kind {
	case "session.compaction.started":
		return c.toolCall(object{"id": id, "name": "Compacting context"})
	case "session.compaction.delta":
		update["rawOutput"] = d["text"]
		return c.update(update)
	case "session.compaction.ended":
		update["status"], update["title"] = "completed", "Compacted context"
	case "session.compaction.failed":
		failure = str(obj(d["error"])["message"])
		if failure == "" {
			failure = "OpenCode compaction failed"
		}
		update["status"], update["title"] = "failed", "Compaction failed"
	default:
		return nil
	}
	if err := c.update(update); err != nil {
		return err
	}
	if c.oc.compacting {
		c.oc.compacting = false
		return c.finishNative(failure)
	}
	return nil
}
