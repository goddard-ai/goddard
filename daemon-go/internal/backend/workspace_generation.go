package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"runtime"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

func firstCharacters(s string, n int) string {
	for pos := range s {
		if n == 0 {
			return s[:pos]
		}
		n--
	}
	return s
}

func (b *WorkspaceFileBackend) workspaceGenerate(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "include_unstaged", "invocation", "current_title", "user_request", "completion", "request", "scrollback", "shell")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	var i generationInvocation
	if json.Unmarshal(fields["invocation"], &i) != nil || i.Binary == "" {
		return nil, errors.New("invalid generation invocation")
	}
	provider, ok := providers.CanonicalProvider(i.Provider)
	if !ok {
		return nil, errors.New("unknown generation provider")
	}
	i.Provider = provider
	var prompt, description, kind, key string
	switch action {
	case "generateCommitMessage":
		var include *bool
		if json.Unmarshal(fields["include_unstaged"], &include) != nil || include == nil {
			return nil, errors.New("invalid include_unstaged")
		}
		prompt, err = commitGenerationPrompt(ctx, cwd, *include)
		if err != nil {
			return nil, err
		}
		description, kind, key = "a commit message", "commitMessage", "message"
	case "generateSessionTitle":
		var title, request, completion string
		if requiredWorkspaceString(fields, "current_title", &title) != nil || requiredWorkspaceString(fields, "user_request", &request) != nil || requiredWorkspaceString(fields, "completion", &completion) != nil {
			return nil, errors.New("invalid task title context")
		}
		prompt = fmt.Sprintf("Write a clear, specific title for this task's product goal. Name the capability, fix, or user outcome, preserving the current title's recognizable subject unless the user's goal has genuinely changed. Do not name routine implementation or delivery steps such as rebasing, merging, committing, pushing, running tests, or cleanup. Use the original request, current goal, and chronological recent requests as the primary context; the latest outcome is supporting evidence, not the task's identity. Return exactly one line, at most 80 characters, without quotes, Markdown, or a trailing period. Do not call tools.\n\nCurrent title: %s\nTask context: %s\nLatest outcome: %s", firstCharacters(title, 160), firstCharacters(request, 30000), firstCharacters(completion, 2000))
		description, kind, key = "a task title", "sessionTitle", "title"
	case "generateTerminalCommand":
		var request, shell, scrollback string
		if requiredWorkspaceString(fields, "request", &request) != nil || (fields["shell"] != nil && json.Unmarshal(fields["shell"], &shell) != nil) || (fields["scrollback"] != nil && json.Unmarshal(fields["scrollback"], &scrollback) != nil) {
			return nil, errors.New("invalid shell command context")
		}
		request = strings.TrimSpace(request)
		if request == "" {
			return nil, errors.New("describe the command to generate")
		}
		prompt = terminalGenerationPrompt(ctx, cwd, request, strings.TrimSpace(shell), strings.TrimSpace(scrollback))
		description, kind, key = "a shell command", "terminalCommand", "command"
	default:
		return nil, errors.New("unknown generation operation")
	}
	probe := b.CommandProbe
	if probe == nil {
		probe = &FixtureProviderProbeBackend{}
	}
	env, err := probe.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
	}
	search := providers.CurrentSearchEnvironment()
	for _, pair := range env {
		if path, ok := strings.CutPrefix(pair, "PATH="); ok {
			search.ShellPath = &path
		}
	}
	if path, ok := search.ChildSearchPath(i.Binary); ok {
		env = append(env, "PATH="+path)
	}
	if !strings.ContainsAny(i.Binary, "/\\\\") {
		if resolved, ok := search.FindExecutable(i.Binary); ok && filepath.IsAbs(resolved) {
			i.Binary = resolved
		}
	}
	out, err := i.generate(ctx, env, cwd, prompt, description, kind == "sessionTitle")
	if err != nil {
		return nil, err
	}
	switch kind {
	case "commitMessage":
		out = normalizeCommitMessage(out)
		if out == "" {
			return nil, fmt.Errorf("%s returned no commit message", providerDisplayNames[provider])
		}
	case "sessionTitle":
		out = strings.TrimRight(strings.TrimSpace(strings.Trim(strings.TrimSpace(out), "\"'\x60")), ".")
		if out == "" || strings.Contains(out, "\n") || utf8.RuneCountInString(out) > 80 {
			return nil, fmt.Errorf("%s returned an invalid task title", providerDisplayNames[provider])
		}
	case "terminalCommand":
		out = normalizeGeneratedCommand(out)
		if out == "" {
			return nil, fmt.Errorf("%s returned no shell command", providerDisplayNames[provider])
		}
	}
	return workspaceResult(map[string]any{"type": kind, key: out})
}

func commitGenerationPrompt(ctx context.Context, cwd string, include bool) (string, error) {
	git := func(args ...string) (string, error) {
		result, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, args...)
		if err != nil {
			return "", err
		}
		if result.exitCode != 0 {
			return "", fmt.Errorf("Git command failed: %w", branchGitFailure(result))
		}
		return strings.TrimRightFunc(strings.ToValidUTF8(string(result.stdout), "�"), unicode.IsSpace), nil
	}
	if _, err := git("rev-parse", "--git-dir"); err != nil {
		return "", err
	}
	status, err := git("diff", "--cached", "--name-status", "--")
	if err != nil {
		return "", err
	}
	staged, err := git("diff", "--cached", "--no-ext-diff", "--no-color", "--")
	if err != nil {
		return "", err
	}
	var unstaged string
	if include {
		status, err = git("status", "--short", "--untracked-files=all")
		if err != nil {
			return "", err
		}
		unstaged, err = git("diff", "--no-ext-diff", "--no-color", "--")
		if err != nil {
			return "", err
		}
	}
	if status == "" && staged == "" && unstaged == "" {
		return "", errors.New("there are no changes to describe")
	}
	body := "Git status:\n" + status + "\n\nStaged diff:\n" + staged
	if include {
		body += "\n\nUnstaged diff (will be included):\n" + unstaged
	}
	note := ""
	if len(body) > 96*1024 {
		end := 96 * 1024
		for !utf8.RuneStart(body[end]) {
			end--
		}
		body = body[:end] + "\n\n[diff truncated]"
		note = " The diff was truncated, so summarize only what is supported by the visible context."
	}
	return fmt.Sprintf("Generate a concise Git commit subject for the changes below.\nReturn exactly one line and nothing else: no quotes, Markdown, prefix, explanation, or trailing period.\nUse imperative mood and at most 72 characters. Do not call tools; all context is included here.%s\n\n%s", note, body), nil
}

func terminalGenerationPrompt(ctx context.Context, cwd, request, shell, scrollback string) string {
	if shell == "" {
		shell = "unknown"
	}
	platform, arch := runtime.GOOS, runtime.GOARCH
	if platform == "darwin" {
		platform = "macos"
	}
	switch arch {
	case "amd64":
		arch = "x86_64"
	case "arm64":
		arch = "aarch64"
	case "386":
		arch = "x86"
	}
	body := fmt.Sprintf("Shell: %s\nOS: %s %s\nWorking directory: %s\n", shell, platform, arch, cwd)
	if status, ok, _ := repoGit(ctx, cwd, "status", "--short", "--untracked-files=all"); ok && status != "" {
		lines := strings.SplitN(status, "\n", 31)
		body += "\nGit status:\n" + strings.Join(lines[:min(30, len(lines))], "\n") + "\n"
	}
	if scrollback != "" {
		start := max(0, len(scrollback)-12*1024)
		for !utf8.RuneStart(scrollback[start]) {
			start++
		}
		body += "\nRecent terminal output:\n" + scrollback[start:] + "\n"
	}
	return fmt.Sprintf("Write a shell command for the request below.\nReturn only the command text itself: no Markdown fences, no explanation, no leading \"$\". One line when one suffices; more only when the request truly needs them. Do not call tools; all context is included here.\n\n%s\nRequest: %s", body, request)
}

func normalizeGeneratedCommand(out string) string {
	lines := strings.Split(strings.TrimSpace(commitANSI.ReplaceAllString(out, "")), "\n")
	for n, line := range lines {
		lines[n] = strings.TrimRightFunc(line, unicode.IsSpace)
	}
	if strings.HasPrefix(lines[0], "\x60\x60\x60") {
		lines = lines[1:]
	}
	if len(lines) > 0 && strings.HasPrefix(strings.TrimSpace(lines[len(lines)-1]), "\x60\x60\x60") {
		lines = lines[:len(lines)-1]
	}
	s := strings.TrimSpace(strings.Join(lines, "\n"))
	if !strings.Contains(s, "\n") {
		for _, prefix := range []string{"Command:", "command:"} {
			if rest, ok := strings.CutPrefix(s, prefix); ok {
				s = strings.TrimSpace(rest)
				break
			}
		}
		s = strings.TrimPrefix(s, "$ ")
		if len(s) >= 2 && s[0] == s[len(s)-1] && strings.ContainsAny(s[:1], "\"'\x60") {
			s = strings.TrimSpace(s[1 : len(s)-1])
		}
	}
	return firstCharacters(s, 4000)
}
