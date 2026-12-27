package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/url"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (b *FixtureProviderProbeBackend) nativeJSON(ctx context.Context, binary, cwd string, result any, args ...string) error {
	data, err := b.nativeOutput(ctx, binary, cwd, args...)
	if err != nil {
		return err
	}
	return json.Unmarshal(data, result)
}

func (b *FixtureProviderProbeBackend) nativeOutput(ctx context.Context, binary, cwd string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	env, err := b.nativeEnvironment(ctx)
	if err != nil {
		return nil, err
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
		return nil, errors.New("provider session output exceeds 64 MiB")
	}
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	if err != nil {
		return nil, err
	}
	return output.data, nil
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
func ampBranch(body string) ([]json.RawMessage, string, error) {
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
	var prior []json.RawMessage
	if json.Unmarshal([]byte(rest[:size]), &prior) != nil || prior == nil {
		return nil, "", bad
	}
	return prior, prompt, nil
}

// Preserve the full message (including tool loops) when forking. Only
// replay projects the logical sequence down to visible text.
type ampLogicalMessage struct {
	raw    json.RawMessage
	prompt bool
}

func expandAmp(messages []json.RawMessage, out *[]ampLogicalMessage) error {
	for _, raw := range messages {
		var msg ampMessage
		if err := json.Unmarshal(raw, &msg); err != nil {
			return err
		}
		prompt := false
		if msg.Role == "user" {
			for i, part := range msg.Content {
				if part.Type != "" && part.Type != "tool_result" {
					prompt = true
				}
				if part.Type != "text" || part.Text == nil {
					continue
				}
				if body, ok := strings.CutPrefix(*part.Text, ampBranchPrefix); ok {
					prior, current, err := ampBranch(body)
					if err != nil {
						return err
					}
					if err := expandAmp(prior, out); err != nil {
						return err
					}
					raw, err = replaceAmpPrompt(raw, i, current)
					if err != nil {
						return err
					}
				}
				break
			}
		}
		*out = append(*out, ampLogicalMessage{raw, prompt})
	}
	return nil
}

func ampEvents(messages []json.RawMessage, events *[]nativeEvent) error {
	var logical []ampLogicalMessage
	if err := expandAmp(messages, &logical); err != nil {
		return err
	}
	for _, entry := range logical {
		var msg ampMessage
		if err := json.Unmarshal(entry.raw, &msg); err != nil {
			return err
		}
		if !entry.prompt && msg.Role != "assistant" {
			continue
		}
		var parts []string
		for _, part := range msg.Content {
			if part.Type == "text" && part.Text != nil {
				parts = append(parts, *part.Text)
			}
		}
		text := strings.Join(parts, "\n\n")
		if strings.TrimSpace(text) == "" {
			text = ""
		}
		if entry.prompt || text != "" {
			*events = append(*events, nativeEvent{role: msg.Role, prompt: entry.prompt, text: text, at: ampTime(msg.Meta.SentAt)})
		}
	}
	return nil
}

func (b *FixtureProviderProbeBackend) loadAmpSession(ctx context.Context, binary, cwd, thread string) (nativeHistory, error) {
	h := nativeHistory{Messages: []nativeMessage{}, Turns: []nativeTurn{}}
	var export struct {
		Created  json.RawMessage
		Messages []json.RawMessage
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

func (b *FixtureProviderProbeBackend) forkAmpSession(ctx context.Context, req providerForkRequest) (map[string]string, error) {
	var export struct{ Messages []json.RawMessage }
	if err := b.nativeJSON(ctx, *req.Binary, *req.CWD, &export, "threads", "export", *req.ThreadID); err != nil {
		return nil, err
	}
	if export.Messages == nil {
		return nil, errors.New("Amp export omitted messages")
	}
	var logical []ampLogicalMessage
	if len(export.Messages) == 0 && req.ForkContext != nil {
		if json.Unmarshal([]byte(*req.ForkContext), &export.Messages) != nil || export.Messages == nil {
			return nil, errors.New("invalid pending Amp context")
		}
	}
	if err := expandAmp(export.Messages, &logical); err != nil {
		return nil, err
	}
	var retained []json.RawMessage
	var turns uint64
	for _, m := range logical {
		if m.prompt {
			if turns == *req.TurnCount {
				break
			}
			turns++
		}
		retained = append(retained, m.raw)
	}
	if turns < *req.TurnCount {
		return nil, errors.New("Amp fork exceeds native turn count")
	}
	cursor := map[string]string{"provider": "amp"}
	if len(retained) > 0 {
		// Encode the context as compact JSON with stable keys and intact numbers.
		raw, err := json.Marshal(retained)
		if err != nil {
			return nil, err
		}
		cursor["forkContext"], err = storage.OrderedProviderJSON(raw)
		if err != nil {
			return nil, err
		}
	}
	output, err := b.nativeOutput(ctx, *req.Binary, *req.CWD, "threads", "new")
	if err != nil {
		return nil, err
	}
	for _, line := range strings.Split(string(output), "\n") {
		id := strings.TrimSpace(line)
		if strings.HasPrefix(id, "T-") && strings.IndexFunc(id, unicode.IsSpace) < 0 && id != *req.ThreadID {
			cursor["threadId"] = id
			return cursor, nil
		}
	}
	return nil, errors.New("Amp returned no independent branch thread")
}

// Locate the exact text value without rebuilding the enclosing message as a
// map. The order of every unrelated field is part of Amp's branch string.
func replaceAmpPrompt(raw json.RawMessage, index int, current string) (json.RawMessage, error) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	field := func(name string) error {
		if _, err := decoder.Token(); err != nil {
			return err
		}
		for decoder.More() {
			key, err := decoder.Token()
			if err != nil {
				return err
			}
			if key == name {
				return nil
			}
			var skip json.RawMessage
			if err := decoder.Decode(&skip); err != nil {
				return err
			}
		}
		return errors.New("missing Amp message field")
	}
	if err := field("content"); err != nil {
		return nil, err
	}
	if _, err := decoder.Token(); err != nil {
		return nil, err
	}
	for range index {
		var skip json.RawMessage
		if err := decoder.Decode(&skip); err != nil {
			return nil, err
		}
	}
	if err := field("text"); err != nil {
		return nil, err
	}
	var original json.RawMessage
	if err := decoder.Decode(&original); err != nil {
		return nil, err
	}
	end := int(decoder.InputOffset())
	encoded, err := json.Marshal(current)
	if err != nil {
		return nil, err
	}
	return bytes.Join([][]byte{raw[:end-len(original)], encoded, raw[end:]}, nil), nil
}
