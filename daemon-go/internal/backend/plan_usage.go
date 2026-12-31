package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os/exec"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
)

func (b *CandidateSettingsBackend) planUsage(ctx context.Context, kind string, command json.RawMessage) (json.RawMessage, error) {
	if kind == "consumeCodexResetCredit" {
		fields, err := exactObject(command, "type", "redeemRequestId")
		if err != nil {
			return nil, err
		}
		var id *string
		if json.Unmarshal(fields["redeemRequestId"], &id) != nil || id == nil || *id == "" {
			return nil, errors.New("invalid reset credit request id")
		}
		if !b.resetCreditMu.TryLock() {
			return nil, errors.New("a Codex reset credit redemption is already in flight")
		}
		defer b.resetCreditMu.Unlock()
		outcome, err := usage.ConsumeCodexResetCredit(ctx, *id)
		if err != nil {
			return nil, err
		}
		// The verdict is authoritative even when the separate refresh fails.
		plan, _ := usage.FetchCodexPlan(ctx)
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "codexResetCredit", "outcome": outcome, "usage": plan}})
	}
	fields, err := exactObject(command, "type", "provider", "binaryOverride", "cliVersion")
	if err != nil {
		return nil, err
	}
	var provider string
	if json.Unmarshal(fields["provider"], &provider) != nil {
		return nil, errors.New("invalid plan usage provider")
	}
	var version, override *string
	for name, dest := range map[string]**string{"binaryOverride": &override, "cliVersion": &version} {
		if raw, ok := fields[name]; ok && json.Unmarshal(raw, dest) != nil {
			return nil, errors.New("invalid plan usage option")
		}
	}
	var plan map[string]any
	switch provider {
	case "amp":
		if b.PlanProviders == nil {
			return nil, errors.New("provider environment unavailable")
		}
		plan, err = b.PlanProviders.ampPlan(ctx, override)
	case "droid", "copilot", "kimi":
		if b.PlanProviders == nil {
			return nil, errors.New("provider environment unavailable")
		}
		env, e := b.PlanProviders.nativeEnvironment(ctx)
		if e != nil {
			return nil, e
		}
		if provider == "kimi" {
			config := map[string]string{}
			for _, entry := range env {
				key, value, ok := strings.Cut(entry, "=")
				if ok && (strings.HasPrefix(key, "KIMI_") || key == "kimi_auth_token") {
					config[key] = value
				}
			}
			plan, err = usage.FetchKimiPlan(ctx, config)
		} else if provider == "droid" {
			plan, err = usage.FetchDroidPlan(ctx, planEnvironment(env, "FACTORY_API_KEY"))
		} else {
			host, token := copilotAccount(ctx, env)
			plan, err = usage.FetchCopilotPlan(ctx, host, token)
		}
	case "cursor":
		plan, err = usage.FetchCursorPlan(ctx)
	case "muse":
		plan, err = usage.FetchMusePlan(ctx)
	case "grok":
		if b.PlanProviders == nil {
			return nil, errors.New("grok is not installed")
		}
		plan, err = b.PlanProviders.grokPlan(ctx, override)
	case "claude":
		plan, err = usage.FetchClaudePlan(ctx, version)
	case "openCode", "openCode2":
		plan, err = usage.FetchOpenCodePlan(ctx)
	case "codex":
		plan, err = usage.FetchCodexPlan(ctx)
	default:
		return nil, errors.New("provider has no plan usage fetcher")
	}
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "planUsage", "usage": plan}})
}

func (b *FixtureProviderProbeBackend) grokPlan(ctx context.Context, override *string) (map[string]any, error) {
	binary, err := b.ResolveProviderBinary(ctx, "grok", override)
	if err != nil {
		return nil, errors.New("grok is not installed")
	}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	env = append(env, "GROK_OAUTH2_REFERRER=waku")
	lifetime, stop := context.WithCancel(ctx)
	defer stop()
	client, closeClient, err := startSessionRPC(lifetime, binary, "", env, "agent", "stdio")
	if err != nil {
		return nil, &usage.PlanError{Key: "usage_error.start_grok_probe"}
	}
	defer func() { stop(); closeClient() }()
	call := func(method string, params any, out any) error {
		deadline, cancel := context.WithTimeout(lifetime, 10*time.Second)
		defer cancel()
		timer := context.AfterFunc(deadline, stop)
		defer timer()
		client.ctx = deadline
		err := client.call(method, params, out)
		if deadline.Err() != nil && ctx.Err() == nil {
			return &usage.PlanError{Key: "usage_error.grok_billing_timeout"}
		}
		return err
	}
	init := map[string]any{"protocolVersion": "1", "clientCapabilities": map[string]any{"fs": map[string]bool{"readTextFile": false, "writeTextFile": false}, "terminal": false}}
	var ready json.RawMessage
	if err := call("initialize", init, &ready); err != nil {
		return nil, err
	}
	var billing map[string]any
	if err := call("_x.ai/billing", struct{}{}, &billing); err != nil {
		return nil, err
	}
	return usage.GrokBilling(billing)
}

func planEnvironment(env []string, key string) string {
	for i := len(env) - 1; i >= 0; i-- {
		if value, ok := strings.CutPrefix(env[i], key+"="); ok {
			return strings.TrimSpace(value)
		}
	}
	return ""
}

func copilotAccount(ctx context.Context, env []string) (string, string) {
	host := strings.TrimPrefix(planEnvironment(env, "GH_HOST"), "api.")
	if host == "" {
		host = "github.com"
	}
	for _, ch := range host {
		if !(ch >= 'a' && ch <= 'z' || ch >= 'A' && ch <= 'Z' || ch >= '0' && ch <= '9' || ch == '.' || ch == '-') {
			return "", ""
		}
	}
	api := "api." + host
	for _, key := range []string{"COPILOT_API_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"} {
		if token := planEnvironment(env, key); token != "" {
			return api, token
		}
	}
	path := planEnvironment(env, "PATH")
	if path == "" {
		return api, ""
	}
	binary, ok := (providers.SearchEnvironment{ShellPath: &path}).FindExecutable("gh")
	if !ok {
		return api, ""
	}
	args := []string{"auth", "token"}
	if host != "github.com" {
		args = append(args, "--hostname", host)
	}
	probe, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(probe, binary, args...)
	cmd.Env = env
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	out := helperOutput{limit: 64 << 10}
	cmd.Stdout = &out
	if subprocess.Run(probe, cmd, "gh:auth") != nil || out.overflow {
		return api, ""
	}
	return api, strings.TrimSpace(out.buf.String())
}

func (b *FixtureProviderProbeBackend) ampPlan(ctx context.Context, override *string) (map[string]any, error) {
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	if key := planEnvironment(env, "AMP_API_KEY"); key != "" {
		return usage.FetchAmpPlan(ctx, key)
	}
	binary, err := b.ResolveProviderBinary(ctx, "amp", override)
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return nil, nil
	}
	probe, cancel := context.WithTimeout(ctx, 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(probe, binary, "usage")
	cmd.Env = append(env, "NO_COLOR=1")
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	stdout, stderr := helperOutput{limit: 1 << 20}, helperOutput{limit: 1 << 20}
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err = subprocess.Run(probe, cmd, "amp:usage")
	fail := func(reason string) error {
		return &usage.PlanError{Key: "usage_error.probe_failed", Args: map[string]string{"provider": "Amp", "error": reason}}
	}
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	if probe.Err() != nil {
		return nil, fail("timeout")
	}
	if cmd.ProcessState == nil {
		return nil, fail("spawn")
	}
	if stdout.overflow || stderr.overflow {
		return nil, fail("output too large")
	}
	text := strings.TrimSpace(stdout.buf.String())
	if text == "" {
		text = strings.TrimSpace(stderr.buf.String())
	}
	if text == "" {
		return nil, fail("empty output")
	}
	if err != nil {
		lower := strings.ToLower(text)
		if strings.Contains(lower, "sign in") || strings.Contains(lower, "log in") {
			return nil, &usage.PlanError{Key: "usage_error.signin_required", Args: map[string]string{"provider": "Amp"}}
		}
		return nil, fail("exit " + strconv.Itoa(cmd.ProcessState.ExitCode()))
	}
	return usage.AmpPlan(text, time.Now())
}
