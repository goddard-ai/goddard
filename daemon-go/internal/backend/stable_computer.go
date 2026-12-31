package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type computerUseSettings struct {
	Grants     []storage.ComputerAppGrant `json:"computer_use_allowed_apps"`
	Enabled    bool                       `json:"computer_use_enabled"`
	Experiment bool                       `json:"computer_use_experiment_enabled"`
}

func (b *CandidateSettingsBackend) computerSettings() (computerUseSettings, []byte, error) {
	var cfg computerUseSettings
	if b.Read == nil {
		return cfg, nil, errors.New("computer use settings unavailable")
	}
	raw, err := b.Read()
	if err == nil {
		err = json.Unmarshal(raw, &cfg)
	}
	return cfg, raw, err
}

func (b *CandidateSettingsBackend) ComputerUseExperiment() (bool, error) {
	cfg, _, err := b.computerSettings()
	return cfg.Experiment, err
}

func (b *CandidateSettingsBackend) SavedComputerUse() (bool, error) {
	cfg, _, err := b.computerSettings()
	return cfg.Enabled && cfg.Experiment, err
}

func (b *CandidateSettingsBackend) stableComputerUse(ctx context.Context, request transport.Request, agent, kind string) (json.RawMessage, error) {
	fields, err := exactObject(request.Command, "type", "code", "title", "timeoutMs", "request")
	if err != nil {
		return nil, err
	}
	if agent != "" {
		if agent != request.SessionID {
			return nil, errors.New("computer use cannot target another task")
		}
		if b.ComputerUsePrincipal == nil {
			return nil, errors.New("computer use authority unavailable")
		}
		principal, err := b.ComputerUsePrincipal(ctx, agent)
		if err != nil {
			return nil, err
		}
		if principal {
			return nil, errors.New("the boss delegates computer use to granted employees")
		}
	}
	cfg, raw, err := b.computerSettings()
	if err != nil {
		return nil, err
	}
	if kind == "agentComputerUseRun" {
		if !validComputerRun(fields["request"]) {
			return nil, errors.New("invalid computer use request")
		}
		var run browserRequest
		if json.Unmarshal(fields["request"], &run) != nil {
			return nil, errors.New("invalid computer use request")
		}
		result := b.runComputerBrowser(ctx, request, cfg, raw, run)
		return json.Marshal(evalFields{"status": "ok", "payload": evalFields{"type": "agentComputerUseResult", "result": result}})
	}
	var code, title *string
	var timeout *uint64
	if kind == "agentComputerUse" {
		if json.Unmarshal(fields["code"], &code) != nil || code == nil || fields["title"] != nil && json.Unmarshal(fields["title"], &title) != nil || fields["timeoutMs"] != nil && json.Unmarshal(fields["timeoutMs"], &timeout) != nil {
			return nil, errors.New("invalid computer use command")
		}
	}
	if !cfg.Enabled || !cfg.Experiment {
		return nil, errors.New("computer use is disabled")
	}
	if b.ComputerRuntime == nil {
		return nil, errComputerUnavailable
	}
	kernel, err := b.ComputerRuntime.computerFor(ctx, request)
	if err != nil {
		return nil, err
	}
	// Pair the generation with the setting under the write lock, then release
	// it before waiting for a tool result or desktop approval.
	b.mu.Lock()
	cfg, _, err = b.computerSettings()
	generation := kernel.current()
	b.mu.Unlock()
	if err != nil {
		return nil, err
	}
	if !cfg.Enabled || !cfg.Experiment {
		return nil, errors.New("computer use is disabled")
	}
	result, err := kernel.call(ctx, generation, code, timeout, title)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentComputerUseResult", "result": result}})
}

func validComputerRun(raw json.RawMessage) bool {
	fields, ok := computerFields(raw, "url", "goal", "values", "verify", "maxActions", "timeoutMs")
	if !ok {
		return false
	}
	var url, goal *string
	var actions *uint8
	var timeout *uint64
	if json.Unmarshal(fields["url"], &url) != nil || url == nil || json.Unmarshal(fields["goal"], &goal) != nil || goal == nil {
		return false
	}
	if v := fields["maxActions"]; v != nil && json.Unmarshal(v, &actions) != nil {
		return false
	}
	if v := fields["timeoutMs"]; v != nil && json.Unmarshal(v, &timeout) != nil {
		return false
	}
	if !computerStrings(fields["values"]) {
		return false
	}
	if verify := fields["verify"]; verify != nil && !bytes.Equal(verify, []byte("null")) {
		v, ok := computerFields(verify, "urlContains", "textContains", "fields")
		if !ok || !computerStrings(v["fields"]) {
			return false
		}
		if value := v["urlContains"]; value != nil && json.Unmarshal(value, &url) != nil {
			return false
		}
		if text := v["textContains"]; text != nil {
			var pieces []*string
			if json.Unmarshal(text, &pieces) != nil || pieces == nil {
				return false
			}
			for _, piece := range pieces {
				if piece == nil {
					return false
				}
			}
		}
	}
	return true
}

// Rust denies unknown fields in the nested request and verification objects.
func computerFields(raw json.RawMessage, names ...string) (map[string]json.RawMessage, bool) {
	fields, err := exactObject(raw, names...)
	var all map[string]json.RawMessage
	return fields, err == nil && json.Unmarshal(raw, &all) == nil && len(all) == len(fields)
}

func computerStrings(raw json.RawMessage) bool {
	if raw == nil {
		return true
	}
	var values map[string]*string
	if json.Unmarshal(raw, &values) != nil || values == nil {
		return false
	}
	for _, v := range values {
		if v == nil {
			return false
		}
	}
	return true
}

var errComputerUnavailable = errors.New("computer use is unavailable for this task")

// Only hold the route lock while verifying ownership. The approval reply
// and cancel commands need that lock while the kernel is running.
func (b *StableRuntimeBackend) computerFor(ctx context.Context, request transport.Request) (*computerKernel, error) {
	if request.StableIngress && !request.DeferredIngress {
		return nil, errComputerUnavailable
	}
	if b.Sessions != nil {
		if err := b.Sessions.CheckComputerControl(ctx, request.SessionID); err != nil {
			return nil, err
		}
	}
	b.mu.Lock()
	route := b.routes[request.SessionID]
	b.mu.Unlock()
	if route == nil {
		return nil, errComputerUnavailable
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.routes[request.SessionID] != route || route.computer == nil || (request.StableIngress || request.RuntimeID != "" && request.RuntimeID != nilTask) && request.RuntimeID != route.runtime {
		return nil, errComputerUnavailable
	}
	return route.computer, nil
}

// Called under the startup route lock before the runtime accepts requests.
func (b *StableRuntimeBackend) bindComputer(ctx context.Context, task string, route *stableStopRoute, k *computerKernel) {
	k.approvals = &computerApprovals{hub: b.Hub, task: task, runtime: route.runtime, authorize: k.authorize}
	b.mu.Lock()
	if b.computerStopping || ctx.Err() != nil {
		b.mu.Unlock()
		k.close()
		return
	}
	b.computerWorkers.Add(1)
	route.computer = k
	b.mu.Unlock()
	go func() {
		defer b.computerWorkers.Done()
		select {
		case <-ctx.Done():
		case <-route.retired:
		}
		k.close()
	}()
}

// WaitComputerShutdown joins kernel cleanup after the daemon cancels its
// runtime context. A retired kernel can outlive its entry in routes.
func (b *StableRuntimeBackend) WaitComputerShutdown() {
	b.mu.Lock()
	b.computerStopping = true
	b.mu.Unlock()
	b.computerWorkers.Wait()
}

// Reject new work synchronously with route removal. Pipe teardown and
// process reaping stay off the backend lock.
func (r *stableStopRoute) retire() {
	if r.computer != nil {
		r.computer.invalidate()
	}
	close(r.retired)
}

// A private REPL caches app and task approvals. Discard its state when
// access is revoked, even if the next request arrives after re-enabling.
func (b *StableRuntimeBackend) updateComputerAccess(before, after []byte) {
	var old, next computerUseSettings
	invalid := json.Unmarshal(before, &old) != nil || json.Unmarshal(after, &next) != nil
	revoke := invalid || old.Enabled && old.Experiment && (!next.Enabled || !next.Experiment)
	retained := map[string]bool{}
	for _, grant := range next.Grants {
		if grant.Verified {
			retained[grant.BundleID] = true
		}
	}
	for _, grant := range old.Grants {
		if grant.Verified && !retained[grant.BundleID] {
			revoke = true
		}
	}
	if !revoke {
		return
	}
	b.mu.Lock()
	var kernels []*computerKernel
	for _, route := range b.routes {
		if k := route.computer; k != nil {
			k.cancel()
			kernels = append(kernels, k)
		}
	}
	b.mu.Unlock()
	for _, k := range kernels {
		k.gate <- struct{}{}
		k.disconnect()
		<-k.gate
	}
}

func (b *CandidateSettingsBackend) runComputerBrowser(ctx context.Context, request transport.Request, cfg computerUseSettings, raw []byte, run browserRequest) evalFields {
	if !cfg.Enabled || !cfg.Experiment {
		return browserUnavailable("computer_use_disabled")
	}
	if _, err := b.resolveEvalConfig(ctx, raw, nil); err != nil {
		return browserUnavailable("jev_not_configured")
	}
	if b.ComputerRuntime == nil {
		return browserUnavailable("computer_use_unavailable_for_task")
	}
	kernel, err := b.ComputerRuntime.computerFor(ctx, request)
	if err != nil {
		return browserUnavailable("computer_use_unavailable_for_task")
	}
	b.mu.Lock()
	cfg, raw, err = b.computerSettings()
	generation := kernel.current()
	b.mu.Unlock()
	if err != nil || !cfg.Enabled || !cfg.Experiment {
		return browserUnavailable("computer_use_disabled")
	}
	eval, err := b.resolveEvalConfig(ctx, raw, nil)
	if err != nil {
		return browserUnavailable("jev_not_configured")
	}
	evaluate := func(ctx context.Context, call evalCall) (*evaluation, error) {
		if kernel.authorize != nil && kernel.authorize(ctx) != nil {
			return nil, errComputerUnavailable
		}
		return b.evaluateConfigured(ctx, eval, call, false)
	}
	return runBrowser(ctx, run, generation, kernel.browserTool(generation), evaluate)
}

func (k *computerKernel) browserTool(generation <-chan struct{}) browserTool {
	return func(ctx context.Context, name string, args evalFields, timeout uint64) (json.RawMessage, error) {
		// Only internal action names are executable. Page content and caller
		// values are serialized JSON data, never source fragments.
		switch name {
		case "start_session", "browser_prepare", "list_windows", "get_browser_state", "browser_navigate", "browser_click", "browser_type", "browser_pointer", "end_session":
		default:
			return nil, errors.New("unknown computer tool")
		}
		encoded, err := json.Marshal(args)
		if err != nil {
			return nil, err
		}
		code := "var goddardJevResult = await cua." + name + "(" + string(encoded) + "); jsRepl.write(JSON.stringify({isError: goddardJevResult.isError === true, structuredContent: goddardJevResult.structuredContent ?? null, content: goddardJevResult.content ?? []}));"
		title := "Jev Computer Use"
		if name == "end_session" {
			title = "End Jev Computer Use"
		}
		return k.invoke(ctx, generation, &code, &timeout, &title, true)
	}
}
