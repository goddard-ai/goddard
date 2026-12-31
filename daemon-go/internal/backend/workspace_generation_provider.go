package backend

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type generationInvocation struct {
	Provider string
	Binary   string
	Model    *string
	Effort   *string `json:"reasoning_effort"`
}

// Only title generation honors the caller's selected Claude and Codex models.
func (i generationInvocation) arguments(prompt string, title bool, settings string, museNoLog bool) []string {
	var args []string
	option := func(flag string, value *string) {
		if value != nil {
			args = append(args, flag, *value)
		}
	}
	switch i.Provider {
	case "antigravity":
		args = []string{"-p", prompt}
		option("--model", i.Model)
		return args
	case "amp":
		args = []string{"--execute", "--no-color", "--no-ide", "--no-notifications", "--settings-file", settings}
		option("--mode", i.Model)
		option("--effort", i.Effort)
	case "claude":
		model, effort := "claude-haiku-4-5", "low"
		if title {
			if i.Model != nil {
				model = *i.Model
			}
			if i.Effort != nil {
				effort = *i.Effort
			}
		}
		args = []string{"--print", "--output-format", "text", "--permission-mode", "plan", "--tools", "", "--disable-slash-commands", "--no-session-persistence", "--no-chrome", "--model", model, "--effort", effort}
	case "codex":
		model, effort := "gpt-5.6-luna", "none"
		if title && i.Model != nil && *i.Model != model {
			model = *i.Model
			effort = "low"
		}
		args = []string{"exec", "--sandbox", "read-only", "--ephemeral", "--color", "never", "--skip-git-repo-check", "--model", model, "-c", `model_reasoning_effort="` + effort + `"`}
	case "copilot":
		args = []string{"--silent", "--no-custom-instructions"}
		option("--model", i.Model)
		args = append(args, "-p")
	case "cursor":
		args = []string{"--print", "--output-format", "text", "--mode", "ask", "--sandbox", "enabled", "--trust"}
		option("--model", i.Model)
	case "deepSeek":
		args = []string{"--profile", "headless"}
	case "devin":
		option("--model", i.Model)
		args = append(args, "--respect-workspace-trust", "false", "--print", "--")
	case "droid":
		args = []string{"exec", "--output-format", "text"}
		option("--model", i.Model)
	case "fx":
		args = []string{"ask", "--no-save", "--no-color", "--"}
	case "openCode":
		args = []string{"run", "--standalone", "--agent", "plan"}
		if i.Model != nil {
			model := *i.Model
			if i.Effort != nil {
				model += "#" + *i.Effort
			}
			args = append(args, "--model", model)
		}
	case "grok":
		args = []string{"--single", prompt, "--output-format", "plain", "--permission-mode", "plan", "--tools", "", "--no-memory", "--no-subagents", "--disable-web-search", "--verbatim"}
		option("--model", i.Model)
		option("--reasoning-effort", i.Effort)
		return args
	case "kimi":
		args = []string{"--prompt", prompt, "--output-format", "text"}
		option("--model", i.Model)
		return args
	case "goose":
		args = []string{"run", "--no-session"}
		option("--model", i.Model)
		args = append(args, "--text")
	case "muse":
		args = []string{"exec"}
		if museNoLog {
			args = append(args, "--no-session-log")
		}
		option("--model", i.Model)
	case "ohMyPi", "pi":
		args = []string{"--print", "--no-session", "--no-tools"}
		if i.Provider == "pi" {
			args = append(args, "--no-context-files", "--no-extensions", "--no-skills", "--no-prompt-templates", "--no-approve")
		} else {
			args = append(args, "--no-rules", "--no-extensions", "--no-skills")
		}
		option("--model", i.Model)
		option("--thinking", i.Effort)
	}
	return append(args, prompt)
}

// Continue draining the child after the diagnostic limit so a verbose
// provider can finish without blocking on a full pipe.
type generationOutput struct {
	limit     int
	data      []byte
	truncated bool
}

func (w *generationOutput) Write(p []byte) (int, error) {
	n := min(len(p), w.limit-len(w.data))
	w.data = append(w.data, p[:n]...)
	w.truncated = w.truncated || n < len(p)
	return len(p), nil
}

func (w *generationOutput) text() string {
	s := strings.ToValidUTF8(string(w.data), "�")
	if w.truncated {
		s += "\n[diagnostic output truncated]\n"
	}
	return s
}

func (i generationInvocation) run(ctx context.Context, env []string, cwd string, timeout time.Duration, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, i.Binary, args...)
	prepareProjectCommand(cmd)
	cmd.Dir = cwd
	cmd.Env = append(env, "NO_COLOR=1", "CI=1")
	cmd.WaitDelay = time.Second
	stdout, stderr := generationOutput{limit: 1 << 20}, generationOutput{limit: 256 << 10}
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := subprocess.Run(ctx, cmd, "provider:generate")
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	if err != nil {
		if cmd.ProcessState == nil {
			return "", err
		}
		detail := strings.TrimSpace(commitANSI.ReplaceAllString(stderr.text(), ""))
		if detail == "" {
			detail = fmt.Sprintf("process exited with exit status: %d", cmd.ProcessState.ExitCode())
		}
		if utf8.RuneCountInString(detail) > 4000 {
			detail = firstCharacters(detail, 4000) + "\n…output truncated"
		}
		return "", errors.New(detail)
	}
	return stdout.text(), nil
}

func (i generationInvocation) generate(ctx context.Context, env []string, cwd, prompt, description string, title bool) (string, error) {
	var settings string
	if i.Provider == "amp" {
		file, err := os.CreateTemp("", "waku-amp-commit-*.json")
		if err != nil {
			return "", errors.New("could not prepare Amp generation settings")
		}
		settings = file.Name()
		defer os.Remove(settings)
		_, err = file.WriteString(`{"amp.tools.enable":[],"amp.notifications.enabled":false,"amp.skills.disableClaudeCodeSkills":true}`)
		if closeErr := file.Close(); err != nil || closeErr != nil {
			return "", errors.New("could not prepare Amp generation settings")
		}
	}
	var museNoLog bool
	if i.Provider == "muse" {
		help, err := i.run(ctx, env, cwd, 10*time.Second, "exec", "--help")
		museNoLog = err == nil && strings.Contains(help, "--no-session-log")
	}
	out, err := i.run(ctx, env, cwd, 180*time.Second, i.arguments(prompt, title, settings, museNoLog)...)
	if err != nil {
		return "", fmt.Errorf("%s could not generate %s: %w", providerDisplayNames[i.Provider], description, err)
	}
	return out, nil
}
