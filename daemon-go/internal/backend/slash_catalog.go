package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"net/url"
	"os/exec"
	"strconv"
	"strings"
	"time"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type slashEntry struct {
	Name, Description, Source, ArgumentHint, ID string
	ShortDescription                            *string
	Enabled                                     *bool
	Interface                                   struct{ ShortDescription *string }
	SourceInfo                                  struct{ Scope string }
	Input                                       struct{ Hint string }
	State                                       struct{ Status string }
}

func catalogEntries(provider string, entries []slashEntry) []slashCommand {
	var out []slashCommand
	for _, e := range entries {
		scope, hint := "Builtin", ""
		switch provider {
		case "amp":
			scope = "Skill"
		case "codex":
			if e.Enabled != nil && !*e.Enabled {
				continue
			}
			scope = "Skill"
			if e.ShortDescription != nil {
				e.Description = *e.ShortDescription
			} else if e.Interface.ShortDescription != nil {
				e.Description = *e.Interface.ShortDescription
			}
		case "claude":
			hint = e.ArgumentHint
		case "pi", "ohMyPi":
			hint = e.Input.Hint
			if e.Source == "skill" {
				scope = "Skill"
				e.Name = strings.TrimPrefix(e.Name, "skill:")
			}
			if provider == "pi" && e.Source == "prompt" {
				scope = "User"
				if e.SourceInfo.Scope == "project" {
					scope = "Project"
				}
			}
		}
		name := strings.TrimLeft(strings.TrimSpace(e.Name), "/")
		if name == "" || strings.IndexFunc(name, unicode.IsSpace) >= 0 {
			continue
		}
		command := slashCommand{Name: name, Scope: scope, Description: strings.TrimSpace(e.Description)}
		if hint = strings.TrimSpace(hint); hint != "" {
			command.Hint = &hint
		}
		out = append(out, command)
		if len(out) == slashLimit {
			break
		}
	}
	return out
}

func (b *FixtureProviderProbeBackend) slashCatalog(parent context.Context, provider, root string, override *string) []slashCommand {
	switch provider {
	case "amp", "claude", "codex", "pi", "ohMyPi", "openCode":
	default:
		return nil
	}
	budget := 10 * time.Second
	if provider == "openCode" {
		budget += 25 * time.Second
	}
	ctx, cancel := context.WithTimeout(parent, budget)
	defer cancel()
	binary, err := b.ResolveProviderBinary(ctx, provider, override)
	if err != nil {
		return nil
	}
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	if provider == "openCode" {
		dir, err := canonicalExisting(root)
		if err != nil {
			return nil
		}
		client := b.openCodeCommandService(ctx, binary)
		if client == nil {
			return nil
		}
		defer client.close()
		query, stop := context.WithTimeout(ctx, 10*time.Second)
		defer stop()
		return openCodeSlashCommands(query, client, dir)
	}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil
	}
	var args []string
	var input string
	switch provider {
	case "amp":
		args = []string{"skill", "list", "--json"}
	case "claude":
		args = []string{"--output-format", "stream-json", "--verbose", "--input-format", "stream-json", "--no-session-persistence", "--mcp-config", `{"mcpServers":{}}`, "--strict-mcp-config", "--setting-sources", "user,project,local"}
		input = `{"type":"control_request","request_id":"waku-initialize-catalog","request":{"subtype":"initialize"}}`
		env = append(env, "ENABLE_CLAUDEAI_MCP_SERVERS=false")
	case "codex":
		args = []string{"app-server", "--listen", "stdio://"}
		input = `{"id":0,"method":"initialize","params":{"clientInfo":{"name":"waku","title":"Goddard","version":"0.1.0"},"capabilities":{"experimentalApi":true}}}`
	case "pi":
		args = []string{"--mode", "rpc", "--no-session", "--offline"}
		input = `{"id":"waku-command-catalog","type":"get_commands"}`
		env = append(env, "PI_SKIP_VERSION_CHECK=1")
	case "ohMyPi":
		args = []string{"--mode", "rpc", "--no-session"}
	}
	releasePermit, permitErr := subprocess.Acquire(ctx, "provider:commands")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, args...)
	cmd.Dir, cmd.Env, cmd.WaitDelay = root, env, time.Second
	prepareProjectCommand(cmd)
	if provider == "amp" {
		output := catalogOutput{cancel: cancel, limit: 4 << 20}
		cmd.Stdout = &output
		var result struct{ Skills []slashEntry }
		if cmd.Run() != nil || output.overflow || json.Unmarshal(output.data, &result) != nil {
			return nil
		}
		return catalogEntries(provider, result.Skills)
	}
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil
	}
	defer stdin.Close()
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil
	}
	defer stdout.Close()
	if cmd.Start() != nil {
		return nil
	}
	defer func() { killProjectCommand(cmd); _ = cmd.Wait() }()
	stop := context.AfterFunc(ctx, func() { _ = stdout.Close() })
	defer stop()
	if _, err := stdin.Write([]byte(input + "\n")); err != nil {
		return nil
	}
	if provider != "codex" {
		_ = stdin.Close()
	}
	if provider == "claude" {
		var reply struct {
			Commands []slashEntry
			Response struct {
				Response struct{ Commands []slashEntry }
			}
		}
		if json.Unmarshal(readClaudeInitialization(stdout), &reply) != nil {
			return nil
		}
		entries := reply.Response.Response.Commands
		if entries == nil {
			entries = reply.Commands
		}
		return catalogEntries(provider, entries)
	}
	scanner := bufio.NewScanner(stdout)
	scanner.Buffer(make([]byte, 4096), 4<<20)
	if provider == "codex" {
		return codexSlashCommands(scanner, json.NewEncoder(stdin), root)
	}
	for scanner.Scan() {
		var msg struct {
			ID, Type string
			Success  bool
			Commands []slashEntry
			Data     struct{ Commands []slashEntry }
		}
		if json.Unmarshal(scanner.Bytes(), &msg) != nil {
			continue
		}
		if provider == "pi" && msg.ID == "waku-command-catalog" && msg.Success {
			return catalogEntries(provider, msg.Data.Commands)
		}
		if provider == "ohMyPi" && msg.Type == "available_commands_update" {
			return catalogEntries(provider, msg.Commands)
		}
	}
	return nil
}

func codexSlashCommands(scanner *bufio.Scanner, encoder *json.Encoder, root string) []slashCommand {
	var features, skills []slashCommand
	var initialized, haveFeatures, haveSkills bool
	for scanner.Scan() {
		var msg struct {
			ID     *int
			Result struct {
				Data []struct {
					Name, Cwd string
					Enabled   bool
					Skills    []slashEntry
				}
			}
		}
		if !providers.ValidCatalogJSON(scanner.Bytes()) || json.Unmarshal(scanner.Bytes(), &msg) != nil || msg.ID == nil {
			continue
		}
		if !initialized {
			if *msg.ID != 0 {
				continue
			}
			for _, req := range []map[string]any{
				{"method": "initialized", "params": map[string]any{}},
				{"method": "experimentalFeature/list", "id": 1, "params": map[string]any{"cursor": nil, "limit": slashLimit, "threadId": nil}},
				{"method": "skills/list", "id": 2, "params": map[string]any{"cwds": []string{root}}},
			} {
				if encoder.Encode(req) != nil {
					return nil
				}
			}
			initialized = true
			continue
		}
		switch *msg.ID {
		case 1:
			if haveFeatures {
				continue
			}
			haveFeatures = true
			for _, feature := range msg.Result.Data {
				if !feature.Enabled {
					continue
				}
				c := slashCommand{Scope: "Builtin"}
				switch feature.Name {
				case "fast_mode":
					c.Name = "fast"
				case "goals":
					c.Name = "goal"
					hint := "[<objective>|clear|edit|pause|resume]"
					c.Hint = &hint
				default:
					continue
				}
				c.Description = localization.Translate("commands." + c.Name + "_description")
				features = append(features, c)
			}
		case 2:
			if haveSkills {
				continue
			}
			haveSkills = true
			var entries []slashEntry
			for _, group := range msg.Result.Data {
				if group.Cwd == root {
					entries = group.Skills
					break
				}
				entries = append(entries, group.Skills...)
			}
			skills = catalogEntries("codex", entries)
		}
		if haveFeatures && haveSkills {
			break
		}
	}
	return append(features, skills...)
}

func openCodeSlashCommands(ctx context.Context, client *openCodeClient, dir string) []slashCommand {
	query := "?" + url.Values{"location[directory]": {dir}}.Encode()
	var latest []slashCommand
	for ctx.Err() == nil {
		var plugins, commands struct{ Data []slashEntry }
		raw, ok := client.get("/api/plugin"+query, openCodeCatalogLimit)
		known := ok && json.Unmarshal(raw, &plugins) == nil && plugins.Data != nil
		ready := map[string]bool{}
		for _, p := range plugins.Data {
			if p.State.Status == "active" || p.State.Status == "failed" {
				ready[p.ID] = true
			}
		}
		raw, ok = client.get("/api/command"+query, openCodeCatalogLimit)
		if !ok || json.Unmarshal(raw, &commands) != nil {
			return latest
		}
		latest = catalogEntries("openCode", commands.Data)
		if !known && len(latest) > 0 || (ready["opencode.command"] || ready["command"]) && (ready["opencode.config.command"] || ready["config-command"]) && (ready["opencode.config.skill"] || ready["config-skill"]) {
			break
		}
		select {
		case <-ctx.Done():
			return latest
		case <-time.After(100 * time.Millisecond):
		}
	}
	return latest
}

// Command discovery may start the user's shared service. Passive model and
// history queries must continue to call attachOpenCode directly.
var openCodeLaunch = make(chan struct{}, 1)

func (b *FixtureProviderProbeBackend) openCodeCommandService(ctx context.Context, binary string) *openCodeClient {
	select {
	case openCodeLaunch <- struct{}{}:
		defer func() { <-openCodeLaunch }()
	case <-ctx.Done():
		return nil
	}
	if client := attachOpenCode(ctx); client != nil {
		return client
	}
	if binary == "" {
		resolved, err := b.ResolveProviderBinary(ctx, "openCode", nil)
		if err != nil {
			return nil
		}
		binary = resolved
	}
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil
	}
	// OpenCode 1 ignores --service and would leave an unregistered server.
	probe, cancel := context.WithTimeout(ctx, 5*time.Second)
	version := exec.CommandContext(probe, binary, "--version")
	version.Env = env
	version.WaitDelay = time.Second
	prepareProjectCommand(version)
	var stdout, stderr providerVersionPrefix
	version.Stdout, version.Stderr = &stdout, &stderr
	_ = subprocess.Run(probe, version, "opencode:--version")
	cancel()
	line, _, _ := strings.Cut(strings.TrimSpace(string(stdout.data)+"\n"+string(stderr.data)), "\n")
	line = strings.TrimSpace(line)
	major, _, _ := strings.Cut(line, ".")
	if n, err := strconv.ParseUint(major, 10, 64); err == nil && n <= 1 && len(strings.Fields(line)) == 1 {
		return nil
	}
	if ctx.Err() != nil {
		return nil
	}
	launcher := exec.Command(binary, "serve", "--service")
	launcher.Env = env
	if launcher.Start() != nil {
		return nil
	}
	// The registered service belongs to the provider and outlives this query.
	go func() { _ = launcher.Wait() }()
	deadline := time.NewTimer(20 * time.Second)
	defer deadline.Stop()
	tick := time.NewTicker(100 * time.Millisecond)
	defer tick.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case <-deadline.C:
			return nil
		case <-tick.C:
			if client := attachOpenCode(ctx); client != nil {
				return client
			}
		}
	}
}

// EnsureOpenCodeService runs in the daemon so the shared service never
// inherits a task's ingress descriptor or its process group.
func (b *FixtureProviderProbeBackend) EnsureOpenCodeService(ctx context.Context, binary string) bool {
	client := b.openCodeCommandService(ctx, binary)
	if client == nil {
		return false
	}
	client.close()
	return true
}
