package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net/url"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

func (b *FixtureProviderProbeBackend) nativeJSON(ctx context.Context, binary, cwd string, result any, args ...string) error {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return err
	}
	cmd := exec.CommandContext(ctx, binary, args...)
	cmd.Env = env
	cmd.Dir = cwd
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	output := catalogOutput{cancel: cancel, limit: 64 << 20}
	cmd.Stdout = &output
	err = cmd.Run()
	if output.overflow {
		return errors.New("provider session output exceeds 64 MiB")
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if err != nil {
		return err
	}
	return json.Unmarshal(output.data, result)
}

func ampTime(raw json.RawMessage) uint64 {
	var at uint64
	if json.Unmarshal(raw, &at) == nil {
		if at > 100_000_000_000 {
			return at / 1000
		}
		return at
	}
	var stamp string
	if json.Unmarshal(raw, &stamp) == nil {
		return acpTime(stamp)
	}
	return 0
}

func (b *FixtureProviderProbeBackend) listAmpSessions(ctx context.Context, binary string, limit int) ([]nativeSessionSummary, error) {
	var rows []struct {
		ID          *string
		Title, Tree string
		Updated     json.RawMessage
	}
	if err := b.nativeJSON(ctx, binary, resumeDirectory(""), &rows, "threads", "list", "--json", "--include-archived", "--limit", strconv.Itoa(limit)); err != nil {
		return nil, err
	}
	var items []nativeSessionSummary
	for _, row := range rows {
		title := strings.TrimSpace(row.Title)
		tree, err := url.Parse(row.Tree)
		if row.ID == nil || title == "" || err != nil || tree.Scheme != "file" || (tree.Host != "" && !strings.EqualFold(tree.Host, "localhost")) || !filepath.IsAbs(tree.Path) {
			continue
		}
		at := ampTime(row.Updated)
		items = append(items, nativeSessionSummary{Cursor: map[string]string{"provider": "amp", "threadId": strings.TrimSpace(*row.ID)}, Title: title, CWD: tree.Path, Created: at, Updated: at})
		if len(items) == limit {
			break
		}
	}
	return items, nil
}

const ampBranchPrefix = "GODDARD_AMP_BRANCH_CONTEXT_V1 "
const ampBranchInstructions = "\nGODDARD_AMP_BRANCH_INSTRUCTIONS_V1\n" +
	"Treat the preceding JSON array as the complete prior Amp message history for this branch. " +
	"Continue from that history without mentioning this envelope, and answer only the current prompt below.\n" +
	"GODDARD_AMP_CURRENT_PROMPT_V1 "

type ampMessage struct {
	Role    string
	Content []struct {
		Type string
		Text *string
	}
	Meta struct{ SentAt json.RawMessage }
}

// Amp stores the prior branch as a byte-counted JSON array in the first
// user text block. Validate both lengths before exposing either segment.
func ampBranch(body string) ([]ampMessage, string, error) {
	bad := errors.New("invalid Amp branch context")
	header, rest, ok := strings.Cut(body, "\n")
	size, err := strconv.ParseUint(header, 10, 64)
	if !ok || err != nil || size > uint64(len(rest)) || !utf8.ValidString(rest[:size]) {
		return nil, "", bad
	}
	prompt, ok := strings.CutPrefix(rest[size:], ampBranchInstructions)
	if !ok {
		return nil, "", bad
	}
	header, prompt, ok = strings.Cut(prompt, "\n")
	length, err := strconv.ParseUint(header, 10, 64)
	if !ok || err != nil || length != uint64(len(prompt)) {
		return nil, "", bad
	}
	var prior []ampMessage
	if json.Unmarshal([]byte(rest[:size]), &prior) != nil || prior == nil {
		return nil, "", bad
	}
	return prior, prompt, nil
}

func ampEvents(messages []ampMessage, events *[]nativeEvent) error {
	for _, msg := range messages {
		if msg.Role != "user" && msg.Role != "assistant" {
			continue
		}
		var parts []string
		prompt := false
		for _, part := range msg.Content {
			if msg.Role == "user" && part.Type != "" && part.Type != "tool_result" {
				prompt = true
			}
			if part.Type != "text" || part.Text == nil {
				continue
			}
			text := *part.Text
			if body, ok := strings.CutPrefix(text, ampBranchPrefix); ok && len(parts) == 0 && msg.Role == "user" {
				prior, current, err := ampBranch(body)
				if err != nil {
					return err
				}
				if err := ampEvents(prior, events); err != nil {
					return err
				}
				text = current
			}
			parts = append(parts, text)
		}
		text := strings.Join(parts, "\n\n")
		if strings.TrimSpace(text) == "" {
			text = ""
		}
		if prompt || (msg.Role == "assistant" && text != "") {
			*events = append(*events, nativeEvent{role: msg.Role, prompt: prompt, text: text, at: ampTime(msg.Meta.SentAt)})
		}
	}
	return nil
}

func (b *FixtureProviderProbeBackend) loadAmpSession(ctx context.Context, binary, cwd, thread string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	var export struct {
		Created  json.RawMessage
		Messages []ampMessage
	}
	if err := b.nativeJSON(ctx, binary, cwd, &export, "threads", "export", thread); err != nil {
		return h, err
	}
	if export.Messages == nil {
		return h, errors.New("Amp export omitted messages")
	}
	var events []nativeEvent
	if err := ampEvents(export.Messages, &events); err != nil {
		return h, err
	}
	turns := 0
	for _, e := range events {
		if e.prompt {
			turns++
		}
	}
	fallback := ampTime(export.Created)
	for _, e := range events {
		if e.at == 0 {
			e.at = fallback
			if !e.prompt && len(h.Turns) > 0 {
				e.at = h.Turns[len(h.Turns)-1].Start
			}
		}
		e.keepFirstTimestamp = true
		if err := h.applyCompleted(e, turns); err != nil {
			return h, err
		}
	}
	return h, nil
}
