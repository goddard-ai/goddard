package providerbridge

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
	"github.com/gorilla/websocket"
)

type deepSeekSession struct {
	ctx        context.Context
	client     *http.Client
	cancel     context.CancelFunc
	mode, port string
	resume     bool
	last       float64
	streamed   map[[2]uint64]bool
}

func RunDeepSeek(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	mcp, args, err := bridgeMCP(args, stdin)
	if err != nil {
		return err
	}
	preset, args := bridgePreset(args)
	if (len(args) != 4 && len(args) != 5) || !filepath.IsAbs(args[0]) {
		return errors.New("invalid DeepSeek executable")
	}
	switch args[1] {
	case "ask", "auto", "autoAcceptEdits", "fullAccess":
	default:
		return errors.New("invalid DeepSeek permission mode")
	}
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	if len(args) == 5 {
		id, err = wireuuid.Normalize(args[4])
		if err != nil || id != args[4] {
			return errors.New("invalid DeepSeek session")
		}
	}
	c := streamSession{preset: preset, session: id, model: args[2], effort: args[3], out: json.NewEncoder(stdout), pending: map[string]control{}, ds: &deepSeekSession{resume: len(args) == 5, mode: args[1], last: -1, streamed: map[[2]uint64]bool{}}}
	flags := []string{"web", "--host", "127.0.0.1", "--port", "0"}
	probe, stop := context.WithTimeout(ctx, 5*time.Second)
	defer stop()
	cmd := exec.CommandContext(probe, args[0], "web", "--help")
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err = cmd.Start(); err != nil {
		return err
	}
	help, err := io.ReadAll(io.LimitReader(out, 1<<20))
	_ = out.Close()
	_ = cmd.Wait()
	if err != nil || probe.Err() != nil {
		return errors.New("DeepSeek web help unavailable")
	}
	if strings.Contains(string(help), "--no-open") {
		flags = append(flags, "--no-open")
	}
	if mcp.Configured() {
		path, cleanup, err := deepSeekPatch(mcp)
		if err != nil {
			return err
		}
		defer cleanup()
		flags = append(flags, "--patch", path)
	}
	return c.run(ctx, stdin, args[0], flags)
}

func (s *deepSeekSession) close() {
	s.cancel()
	s.client.CloseIdleConnections()
}

// Each task owns its host. Subscribe to both downlinks before creating
// the session, so a fast first event cannot race the history snapshot.
func (c *streamSession) deepSeekConnect(ctx context.Context, out io.Reader, events chan<- event) error {
	s := c.ds
	ready := make(chan string, 1)
	go func() {
		defer close(ready)
		scanner := bufio.NewScanner(out)
		scanner.Buffer(make([]byte, 4096), 4<<20)
		for scanner.Scan() {
			if port := providers.DeepSeekPort(scanner.Text()); port != "" {
				ready <- port
				_, _ = io.Copy(io.Discard, out)
				select {
				case events <- event{err: errors.New("DeepSeek host output closed")}:
				case <-ctx.Done():
				}
				return
			}
		}
	}()
	start, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	select {
	case s.port = <-ready:
		if s.port == "" {
			return errors.New("DeepSeek host unavailable")
		}
	case <-start.Done():
		return start.Err()
	}
	s.ctx, s.cancel = context.WithCancel(ctx)
	s.client = &http.Client{Transport: &http.Transport{}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	dial := websocket.Dialer{}
	for _, path := range []string{"events.mux", "events.host"} {
		ws, _, err := dial.DialContext(start, "ws://127.0.0.1:"+s.port+"/api/"+path, nil)
		if err != nil {
			s.close()
			return errors.New("DeepSeek event stream unavailable")
		}
		go deepSeekDownlink(s.ctx, ws, "ws://127.0.0.1:"+s.port+"/api/"+path, events)
	}
	return nil
}

func deepSeekDownlink(ctx context.Context, ws *websocket.Conn, url string, events chan<- event) {
	dial := websocket.Dialer{HandshakeTimeout: 3 * time.Second}
	for {
		ws.SetReadLimit(8 << 20)
		current := ws
		stop := context.AfterFunc(ctx, func() { _ = current.Close() })
		for {
			var msg object
			if err := ws.ReadJSON(&msg); err != nil {
				break
			}
			select {
			case events <- event{native: true, msg: msg}:
			case <-ctx.Done():
				stop()
				_ = ws.Close()
				return
			}
		}
		stop()
		_ = ws.Close()
		if ctx.Err() != nil {
			return
		}
		for tries := 0; tries < 25; tries++ {
			select {
			case <-ctx.Done():
				return
			case <-time.After(200 * time.Millisecond):
			}
			next, _, err := dial.DialContext(ctx, url, nil)
			if err == nil {
				ws = next
				break
			}
			if tries == 24 {
				select {
				case events <- event{err: errors.New("DeepSeek event stream unavailable")}:
				case <-ctx.Done():
				}
				return
			}
		}
	}
}

func (c *streamSession) deepSeekCall(method string, payload object) (object, error) {
	if strings.HasPrefix(method, "session.") {
		payload["sessionId"] = c.session
	}
	s := c.ds
	raw, ok := providers.DeepSeekRPC(s.ctx, s.client, s.port, method, payload)
	if !ok {
		return nil, fmt.Errorf("DeepSeek %s failed", method)
	}
	var v object
	_ = json.Unmarshal(raw, &v)
	return v, nil
}

func (c *streamSession) deepSeekOpen() error {
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	params := object{"cwd": cwd}
	if !c.ds.resume && c.preset != "" {
		params["agentPreset"] = c.preset
	}
	created, err := c.deepSeekCall("session.create", params)
	if err != nil || created["sessionId"] != c.session {
		return errors.New("DeepSeek session identity was not confirmed")
	}
	history, err := c.deepSeekCall("session.history", object{"maxMessages": 200})
	if err != nil || history == nil {
		return errors.New("DeepSeek history unavailable")
	}
	for _, row := range list(history["events"]) {
		if seq, ok := obj(obj(row)["event"])["seq"].(float64); ok {
			c.ds.last = max(c.ds.last, seq)
		}
	}
	if c.model != "" {
		if err = c.deepSeekModel(c.model, c.effort); err != nil {
			return err
		}
	}
	permission := "workspace-write"
	if c.ds.mode == "fullAccess" {
		permission = "danger-full-access"
	}
	values := obj(obj(history["projections"])["values"])
	if obj(values["permissions"])["currentValue"] != permission {
		r, err := c.deepSeekCall("commands/execute", object{"args": object{"agentId": c.session, "line": "/permission " + permission, "images": []any{}}})
		if err != nil || obj(r["result"])["kind"] != "success" {
			return errors.New("DeepSeek permissions not confirmed")
		}
	}
	return nil
}

func (c *streamSession) deepSeekModel(model, effort string) error {
	provider, name, qualified := strings.Cut(model, "/")
	if !qualified {
		catalog, err := c.deepSeekCall("session.models", object{})
		if err != nil {
			return err
		}
		provider, name = str(obj(catalog["current"])["provider"]), model
	}
	if provider == "" || name == "" {
		return errors.New("invalid DeepSeek model")
	}
	selection := object{"model": name, "provider": provider}
	if effort != "" {
		selection["reasoningEffort"] = effort
	}
	if _, err := c.deepSeekCall("session.selectModel", selection); err != nil {
		return err
	}
	c.model, c.effort = model, effort
	return nil
}

func (c *streamSession) deepSeekMessage(msg object) error {
	p := obj(msg["payload"])
	if p == nil {
		p = msg
	}
	if p["sessionId"] != c.session {
		return nil
	}
	switch p["type"] {
	case "approval/requested", "question/requested":
		return c.deepSeekRequest(str(msg["rpcId"]), p)
	case "approval/resolved", "question/resolved":
		for key, item := range c.pending {
			if item.rpcID == p["questionRpcId"] || (item.request != "" && item.request == p["approvalId"]) {
				delete(c.pending, key)
			}
		}
		return nil
	case "session/subscribed":
		if last, ok := p["lastSeq"].(float64); ok && last > c.ds.last {
			return c.deepSeekRecover(last)
		}
		return nil
	case "session/event":
	default:
		return nil
	}
	e := obj(p["event"])
	seq, ok := e["seq"].(float64)
	if !ok || seq <= c.ds.last {
		return nil
	}
	c.ds.last = seq
	if c.prompt == nil {
		return nil
	}
	d := obj(e["data"])
	step := [2]uint64{tokenCount(d["turn"]), tokenCount(d["step"])}
	switch e["type"] {
	case "turn/start":
		return c.update(object{"sessionUpdate": "user_message_chunk", "content": object{"type": "text", "text": ""}})
	case "turn/end":
		clear(c.ds.streamed)
		reason := obj(d["reason"])
		failure := ""
		switch reason["kind"] {
		case "completed", "max-tokens":
		default:
			failure = str(obj(reason["error"])["message"])
			if failure == "" {
				failure = "DeepSeek ended the turn: " + str(reason["kind"])
			}
		}
		return c.finishNative(failure)
	case "assistant/chunk":
		chunk := obj(d["chunk"])
		switch chunk["type"] {
		case "text-delta", "reasoning-delta":
			c.ds.streamed[step] = true
			return c.deepSeekText(chunk)
		case "usage":
			return c.deepSeekUsage(obj(chunk["usage"]))
		}
	case "assistant/message":
		if !c.ds.streamed[step] {
			for _, part := range list(obj(d["message"])["content"]) {
				if err := c.deepSeekText(obj(part)); err != nil {
					return err
				}
			}
		}
		delete(c.ds.streamed, step)
		return c.deepSeekUsage(obj(d["usage"]))
	case "tool/call":
		if id := str(d["callId"]); id != "" {
			input := d["arguments"]
			if raw, ok := input.(string); ok {
				_ = json.Unmarshal([]byte(raw), &input)
			}
			return c.toolCall(object{"id": id, "name": d["name"], "input": input})
		}
	case "tool/result":
		message := obj(d["message"])
		id := str(obj(message["source"])["callId"])
		parts := list(message["content"])
		if id == "" && len(parts) > 0 {
			id = str(obj(parts[0])["toolCallId"])
		}
		if id != "" {
			status := "completed"
			if d["error"] != nil || (len(parts) > 0 && obj(parts[0])["isError"] == true) {
				status = "failed"
			}
			return c.update(object{"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status, "rawOutput": message["content"]})
		}
	}
	return nil
}
func (c *streamSession) deepSeekText(part object) error {
	switch part["type"] {
	case "text", "text-delta":
		return c.chunk("agent_message_chunk", str(part["text"]))
	case "reasoning", "reasoning-delta":
		return c.chunk("agent_thought_chunk", str(part["text"]))
	}
	return nil
}
func (c *streamSession) deepSeekUsage(usage object) error {
	return c.usage(tokenCount(usage["inputTokens"])+tokenCount(usage["outputTokens"])+tokenCount(usage["cacheReadTokens"])+tokenCount(usage["cacheWriteTokens"]), 0)
}

func (c *streamSession) deepSeekRequest(rpc string, p object) error {
	if rpc == "" || c.prompt == nil || c.interrupted {
		return nil
	}
	for _, item := range c.pending {
		if item.rpcID == rpc {
			return nil
		}
	}
	if len(c.pending) >= 64 {
		return errors.New("too many DeepSeek requests")
	}
	key, err := wireuuid.New()
	if err != nil {
		return err
	}
	pending := control{rpcID: rpc, method: str(p["type"])}
	params := object{"sessionId": c.session}
	method := "session/request_permission"
	if p["type"] == "approval/requested" {
		pending.request = str(p["approvalId"])
		if pending.request == "" {
			return errors.New("invalid DeepSeek approval")
		}
		if c.ds.mode == "fullAccess" || c.ds.mode == "autoAcceptEdits" {
			return c.deepSeekAnswer(pending, object{"outcome": object{"outcome": "selected", "optionId": "allow"}})
		}
		params["toolCall"] = object{"toolCallId": pending.request, "title": "Allow " + str(p["toolName"]) + "? " + str(p["reason"]), "kind": "other", "rawInput": p}
		params["options"] = []object{{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}}
	} else {
		method = "goddard/ask_question"
		for i, raw := range list(p["questions"]) {
			q := obj(raw)
			prompt := strings.TrimSpace(str(q["question"]))
			if prompt == "" {
				continue
			}
			if detail := strings.TrimSpace(str(q["detail"])); detail != "" {
				prompt += "\n\n" + detail
			}
			id := str(q["id"])
			if id == "" {
				id = fmt.Sprintf("question-%d", i)
			}
			pending.questions = append(pending.questions, object{"id": id, "prompt": prompt, "header": str(q["header"]), "options": list(q["options"]), "allowMultiple": q["multiSelect"] == true})
		}
		if len(pending.questions) == 0 {
			return errors.New("invalid DeepSeek questions")
		}
		params["questions"] = pending.questions
	}
	c.pending[key] = pending
	return c.out.Encode(object{"jsonrpc": "2.0", "id": key, "method": method, "params": params})
}

func (c *streamSession) deepSeekAnswer(item control, result object) error {
	if c.interrupted {
		result = nil
	}
	value := object{"sessionId": c.session}
	if item.method == "approval/requested" {
		outcome := obj(result["outcome"])
		value["approvalId"], value["outcome"] = item.request, "rejected"
		if outcome["outcome"] == "selected" && outcome["optionId"] == "allow" {
			value["outcome"] = "allowed-once"
		}
	} else {
		var answers []object
		for _, raw := range item.questions {
			q := obj(raw)
			id := str(q["id"])
			answer := obj(result["answers"])[id]
			inputs := list(answer)
			if str(answer) != "" {
				inputs = []any{answer}
			}
			labels := map[string]bool{}
			for _, choice := range list(q["options"]) {
				labels[str(obj(choice)["label"])] = true
			}
			selected, custom := []string{}, []string{}
			for _, input := range inputs {
				if labels[str(input)] {
					selected = append(selected, str(input))
				} else {
					custom = append(custom, str(input))
				}
			}
			row := object{"id": id, "selected": selected}
			if len(custom) > 0 {
				row["custom"] = strings.Join(custom, ", ")
			}
			answers = append(answers, row)
		}
		value["answer"] = object{"answers": answers}
	}
	body, err := json.Marshal(object{"type": "client-response", "rpcId": item.rpcID, "result": object{"ok": true, "value": value}})
	if err != nil {
		return err
	}
	s := c.ds
	raw, ok := providers.DeepSeekPost(s.ctx, s.client, s.port, "respond", body)
	var response struct{ Accepted bool }
	if !ok || json.Unmarshal(raw, &response) != nil || !response.Accepted {
		return errors.New("DeepSeek did not accept the response")
	}
	return nil
}

// A reconnected mux announces its latest sequence. Fetch only pages we
// missed and replay oldest first through the regular deduplication path.
func (c *streamSession) deepSeekRecover(last float64) error {
	type entry struct {
		seq  float64
		data object
	}
	var entries []entry
	payload := object{"maxMessages": 200}
	before := float64(1 << 53)
	for {
		page, err := c.deepSeekCall("session.history", payload)
		if err != nil {
			return err
		}
		oldest := before
		for _, row := range list(page["events"]) {
			e := obj(obj(row)["event"])
			if seq, ok := e["seq"].(float64); ok {
				oldest = min(oldest, seq)
				if seq > c.ds.last {
					entries = append(entries, entry{seq, e})
				}
			}
		}
		if page["hasMore"] != true || oldest <= c.ds.last || oldest <= 0 {
			break
		}
		if oldest >= before {
			return errors.New("DeepSeek history cursor did not advance")
		}
		before = oldest
		payload["beforeSeq"] = before
	}
	sort.Slice(entries, func(i, j int) bool { return entries[i].seq < entries[j].seq })
	for _, row := range entries {
		if err := c.deepSeekMessage(object{"type": "session/event", "sessionId": c.session, "event": row.data}); err != nil {
			return err
		}
	}
	if c.ds.last < last {
		return errors.New("DeepSeek history missing announced events")
	}
	return nil
}
