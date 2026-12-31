package backend

import (
	"context"
	"encoding/json"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type browserTool func(context.Context, string, evalFields, uint64) (json.RawMessage, error)
type browserEvaluator func(context.Context, evalCall) (*evaluation, error)

type browserRun struct {
	browserDecisions
	tool                 browserTool
	evaluate             browserEvaluator
	generation           <-chan struct{}
	session, target, tab string
	snapshot             *browserSnapshot
	actions              []evalFields
	deadline             time.Time
}

func browserUnavailable(reason string) evalFields {
	return evalFields{"status": "unavailable", "reason": reason, "actions": []any{}}
}

func runBrowser(ctx context.Context, request browserRequest, generation <-chan struct{}, tool browserTool, evaluate browserEvaluator) evalFields {
	if reason := request.validate(); reason != "" {
		return browserUnavailable(reason)
	}
	id, err := wireuuid.New()
	if err != nil {
		return browserUnavailable("computer_use_unavailable_for_task")
	}
	timeout := uint64(60000)
	if request.TimeoutMS != nil {
		timeout = *request.TimeoutMS
	}
	run := browserRun{browserDecisions: newBrowserDecisions(request), generation: generation, tool: tool, evaluate: evaluate, session: "goddard-jev-" + strings.ReplaceAll(id, "-", ""), actions: []evalFields{}, deadline: time.Now().Add(time.Duration(timeout) * time.Millisecond)}
	ctx, cancel := context.WithDeadline(ctx, run.deadline)
	defer cancel()
	go func() {
		select {
		case <-generation:
			cancel()
		case <-ctx.Done():
		}
	}()
	if stop := run.active(ctx, false); stop != nil {
		return stop
	}
	result := run.execute(ctx)
	result["cleanup"] = "incomplete"
	// A lost setup response can still leave a session behind. Cleanup must
	// never cross a reset into a new generation.
	select {
	case <-generation:
	default:
		cleanup, stop := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
		defer stop()
		raw, err := tool(cleanup, "end_session", evalFields{"session": run.session}, 10000)
		if _, refused, ok := browserResponse(raw); err == nil && ok && !refused {
			result["cleanup"] = "ended"
		}
	}
	if result["cleanup"] != "ended" && result["status"] == "verified" {
		result["status"] = "stopped"
		result["reason"] = "browser_cleanup_incomplete"
	}
	return result
}

func (r *browserRun) result(status, reason string) evalFields {
	out := evalFields{"status": status, "reason": reason, "actions": r.actions}
	if s := r.snapshot; s != nil {
		out["page"] = evalFields{"url": r.redact(browserURL(s.Page.URL)), "title": browserLimit(r.redact(s.Page.Title), 2000), "outline": browserLimit(r.redact(s.Outline), 2000)}
	}
	return out
}

func (r *browserRun) active(ctx context.Context, mutation bool) evalFields {
	select {
	case <-r.generation:
		if mutation {
			return r.result("cancelled", "action_may_have_completed")
		}
		return r.result("cancelled", "cancelled_by_user")
	default:
	}
	if time.Until(r.deadline) <= 0 {
		return r.result("stopped", "time_budget_exhausted")
	}
	if ctx.Err() != nil {
		if mutation {
			return r.result("cancelled", "action_may_have_completed")
		}
		return r.result("cancelled", "cancelled_by_user")
	}
	return nil
}

func browserResponse(raw json.RawMessage) (json.RawMessage, bool, bool) {
	var outer struct {
		IsError bool
		Content []struct{ Text string }
	}
	var inner struct {
		IsError    bool
		Structured json.RawMessage `json:"structuredContent"`
	}
	if json.Unmarshal(raw, &outer) != nil || outer.IsError || len(outer.Content) == 0 || json.Unmarshal([]byte(outer.Content[0].Text), &inner) != nil || strings.TrimSpace(outer.Content[0].Text) == "null" {
		return nil, false, false
	}
	var result struct{ Status string }
	_ = json.Unmarshal(inner.Structured, &result)
	return inner.Structured, inner.IsError || result.Status == "refused", true
}

func (r *browserRun) call(ctx context.Context, name string, args evalFields, mutation bool) (json.RawMessage, evalFields) {
	if stop := r.active(ctx, false); stop != nil {
		return nil, stop
	}
	timeout := uint64(max(1, min(30000, time.Until(r.deadline).Milliseconds())))
	raw, err := r.tool(ctx, name, args, timeout)
	if stop := r.active(ctx, mutation); stop != nil {
		return nil, stop
	}
	data, refused, ok := browserResponse(raw)
	if err != nil || !ok {
		if mutation {
			return nil, r.result("stopped", "action_result_uncertain")
		}
		return nil, r.result("stopped", "computer_use_failed")
	}
	if refused {
		if mutation {
			return nil, r.result("stopped", "browser_action_refused")
		}
		return nil, r.result("stopped", "browser_setup_or_observation_refused")
	}
	return data, nil
}

func (r *browserRun) bind(ctx context.Context) evalFields {
	if _, stop := r.call(ctx, "start_session", evalFields{"session": r.session}, false); stop != nil {
		return stop
	}
	data, stop := r.call(ctx, "browser_prepare", evalFields{"session": r.session, "allow_launch": true, "profile": evalFields{"mode": "isolated_new"}}, false)
	if stop != nil {
		return stop
	}
	var setup struct {
		PID *uint32 `json:"prepared_pid"`
	}
	if json.Unmarshal(data, &setup) != nil || setup.PID == nil {
		return r.result("stopped", "browser_setup_failed")
	}
	pid := *setup.PID
	var window *uint64
	for range 20 {
		data, stop = r.call(ctx, "list_windows", evalFields{"pid": pid}, false)
		if stop != nil {
			return stop
		}
		var listing struct {
			Windows []struct {
				PID    *uint32
				Window *uint64 `json:"window_id"`
			}
		}
		if json.Unmarshal(data, &listing) != nil {
			return r.result("stopped", "browser_window_unavailable")
		}
		for _, item := range listing.Windows {
			if item.PID == nil || *item.PID != pid || item.Window == nil {
				continue
			}
			if window != nil {
				return r.result("needs_parent", "browser_window_ambiguous")
			}
			window = item.Window
		}
		if window != nil {
			break
		}
		select {
		case <-ctx.Done():
			return r.active(ctx, false)
		case <-time.After(250 * time.Millisecond):
		}
	}
	if window == nil {
		return r.result("stopped", "browser_window_unavailable")
	}
	data, stop = r.call(ctx, "get_browser_state", evalFields{"pid": pid, "window_id": *window, "session": r.session}, false)
	if stop != nil {
		return stop
	}
	var binding struct {
		Target string `json:"target_id"`
		Tabs   []struct {
			Active bool
			ID     string `json:"tab_id"`
		}
	}
	if json.Unmarshal(data, &binding) != nil || binding.Target == "" || binding.Tabs == nil {
		return r.result("stopped", "browser_binding_failed")
	}
	count := 0
	for _, tab := range binding.Tabs {
		if tab.Active {
			count++
			r.tab = tab.ID
		}
	}
	if count != 1 {
		return r.result("needs_parent", "browser_tab_ambiguous")
	}
	if r.tab == "" {
		return r.result("stopped", "browser_binding_failed")
	}
	r.target = binding.Target
	r.snapshot = &browserSnapshot{}
	args := r.arguments()
	args["url"] = r.request.URL
	_, stop = r.call(ctx, "browser_navigate", args, true)
	return stop
}

func (r *browserRun) arguments() evalFields {
	return evalFields{"session": r.session, "target_id": r.target, "tab_id": r.tab}
}

func (r *browserRun) observe(ctx context.Context) evalFields {
	args := r.arguments()
	args["snapshot_format"] = "semantic_v2"
	args["include_screenshot"] = false
	data, stop := r.call(ctx, "get_browser_state", args, false)
	if stop != nil {
		return stop
	}
	var snapshot browserSnapshot
	if json.Unmarshal(data, &snapshot) != nil || snapshot.Status != "ok" {
		return r.result("stopped", "browser_observation_failed")
	}
	r.snapshot = &snapshot
	return nil
}

func (r *browserRun) execute(ctx context.Context) evalFields {
	if stop := r.bind(ctx); stop != nil {
		return stop
	}
	if stop := r.observe(ctx); stop != nil {
		return stop
	}
	limit := 12
	if r.request.MaxActions != nil {
		limit = int(*r.request.MaxActions)
	}
	last := ""
	unchanged := 0
	for turn := range limit {
		if stop := r.active(ctx, false); stop != nil {
			return stop
		}
		current := r.snapshot.fingerprint()
		if current == last {
			unchanged++
			if unchanged >= 3 {
				return r.result("stopped", "no_progress")
			}
		} else {
			unchanged = 0
		}
		last = current
		choices := r.choices(r.snapshot, current)
		if stop := r.active(ctx, false); stop != nil {
			return stop
		}
		seconds := uint64(max(1, min(5, time.Until(r.deadline)/time.Second)))
		evaluation, err := r.evaluate(ctx, r.decision(r.snapshot, choices, turn, seconds))
		if stop := r.active(ctx, false); stop != nil {
			return stop
		}
		if err != nil || evaluation == nil {
			return r.result("stopped", "evaluation_failed")
		}
		choice := selectBrowserChoice(evaluation.Answers["action"], choices)
		if choice == nil {
			return r.result("stopped", "low_confidence_or_invalid_decision")
		}
		if stop := r.apply(ctx, choice); stop != nil {
			return stop
		}
		if stop := r.observe(ctx); stop != nil {
			return stop
		}
	}
	return r.result("stopped", "action_budget_exhausted")
}

func (r *browserRun) apply(ctx context.Context, c *browserChoice) evalFields {
	switch c.ID {
	case "done":
		if r.request.Verify == nil {
			return r.result("needs_parent", "completion_requires_parent_judgment")
		}
		checks, ok := r.request.Verify.checks(r.snapshot)
		result := r.result("not_verified", "conditions_not_met")
		if ok {
			result["status"] = "verified"
			result["reason"] = "conditions_met"
		}
		result["checks"] = checks
		return result
	case "abstain":
		return r.result("needs_parent", "jev_abstained")
	case "needs_input":
		result := r.result("needs_input", "page_requires_unsupplied_values")
		fields := make([]string, len(c.fields))
		for i, field := range c.fields {
			fields[i] = r.redact(field)
		}
		result["fields"] = fields
		return result
	case "reobserve":
		return nil
	}
	args := r.arguments()
	args["ref"] = c.ref
	action := evalFields{"action": c.action, "label": r.redact(c.label)}
	var tool string
	switch c.action {
	case "click":
		r.clicked[c.key] = true
		tool = "browser_click"
		args["input_route"] = "trusted"
	case "type":
		r.typed[browserLabel(c.key)] = true
		tool = "browser_type"
		args["text"] = r.request.Values[c.key]
		args["replace"] = true
		args["mode"] = "insert_text"
	case "scroll":
		tool = "browser_pointer"
		args["action"] = "scroll"
		args["delta_y"] = c.delta
		args["input_route"] = "trusted"
		action["direction"] = "down"
		if c.delta < 0 {
			action["direction"] = "up"
		}
	default:
		return r.result("stopped", "low_confidence_or_invalid_decision")
	}
	r.actions = append(r.actions, action)
	_, stop := r.call(ctx, tool, args, true)
	return stop
}
