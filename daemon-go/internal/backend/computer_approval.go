package backend

import (
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type computerApprovals struct {
	authorize     func(context.Context) error
	hub           *transport.Hub
	task, runtime string
}

// Field order and the explicit null bundle match ComputerApprovalId in waku-protocol.
type computerApproval struct {
	Nonce  string  `json:"nonce"`
	Scope  string  `json:"scope"`
	App    string  `json:"app_name"`
	Bundle *string `json:"bundle_id"`
}

func (a computerApproval) persistent() bool {
	return a.Bundle != nil && *a.Bundle != "" && a.Scope == "app:"+*a.Bundle
}

func (a computerApproval) card() (string, json.RawMessage, error) {
	args := map[string]string{"app": a.App}
	detailArgs := map[string]string(nil)
	var key, detail string
	switch a.Scope {
	case "clipboard":
		key, detail = "approval_clipboard", "The agent can read or change the clipboard."
	case "desktop":
		key, detail = "approval_desktop", "The agent can inspect or control the whole desktop."
	case "browser":
		key, detail = "approval_browser", "The agent can inspect and control browser tabs."
	case "browser:existing-profile":
		key, detail = "approval_existing_profile", "The agent can attach to the browser's signed-in profile, including its logged-in accounts and cookies."
	default:
		if !a.persistent() {
			return "", nil, errors.New("invalid computer use approval scope")
		}
		key, detail, detailArgs = "approval_app", "The agent can inspect and control "+a.App+" windows.", args
	}
	if a.Bundle != nil && !a.persistent() {
		return "", nil, errors.New("unexpected computer use bundle")
	}
	data, err := json.Marshal(a)
	if err != nil {
		return "", nil, err
	}
	id := transport.ComputerApprovalPrefix + base64.RawURLEncoding.EncodeToString(data)
	option := func(id, label, key string) any {
		return map[string]any{"id": id, "label": label, "labelI18n": map[string]string{"key": key}, "allow": id != "deny"}
	}
	options := []any{option("task", "Allow for task", "computer_use.allow_for_task")}
	if a.persistent() {
		options = append(options, option("always", "Always allow app", "computer_use.always_allow_app"))
	}
	options = append(options, option("deny", "Deny", "common.deny"))
	detailKey := map[string]any{"key": "computer_use." + key}
	if detailArgs != nil {
		detailKey["args"] = detailArgs
	}
	payload, err := json.Marshal(map[string]any{"requestId": id, "title": "Allow Goddard to control " + a.App + "?", "titleI18n": map[string]any{"key": "computer_use.allow_control", "args": args}, "detail": detail, "detailI18n": detailKey, "options": options})
	return id, payload, err
}

func readApproval(dir, name string) (computerApproval, error) {
	var a computerApproval
	path := filepath.Join(dir, name)
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() || info.Size() > 65536 {
		return a, errors.New("invalid computer use request file")
	}
	file, err := os.Open(path)
	if err != nil {
		return a, err
	}
	defer file.Close()
	data, err := io.ReadAll(io.LimitReader(file, 65537))
	if err != nil || len(data) > 65536 || json.Unmarshal(data, &a) != nil || len(a.Nonce) != 32 || name != "approval-request-"+a.Nonce+".json" || a.App == "" {
		return a, errors.New("invalid computer use request")
	}
	_, err = hex.DecodeString(a.Nonce)
	return a, err
}

func publishComputerDecision(dir, nonce, choice string) error {
	file, err := os.CreateTemp(dir, ".decision-")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	_, err = file.WriteString(choice)
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Rename(file.Name(), filepath.Join(dir, "approval-response-"+nonce+".txt"))
}

// The REPL publishes one request at a time and removes it after a timeout.
// Ignore files left by a previous kernel, even if a call died mid-approval.
func (a *computerApprovals) watch(ctx context.Context, dir string) (func(), error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, err
	}
	revisions := map[string]computerPreviewRevision{}
	a.previews(dir, entries, revisions, true)
	seen := map[string]bool{}
	for _, entry := range entries {
		seen[entry.Name()] = true
	}
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		// Fast tools may publish and return before the first tick.
		defer func() { entries, _ := os.ReadDir(dir); a.previews(dir, entries, revisions, false) }()
		ticker := time.NewTicker(50 * time.Millisecond)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				entries, err := os.ReadDir(dir)
				if err != nil {
					return
				}
				a.previews(dir, entries, revisions, false)
				for _, entry := range entries {
					name := entry.Name()
					if seen[name] || !strings.HasPrefix(name, "approval-request-") || !strings.HasSuffix(name, ".json") {
						continue
					}
					seen[name] = true
					if err := a.request(ctx, dir, name, ticker.C); err != nil {
						return
					}
				}
			}
		}
	}()
	return func() { cancel(); <-done }, nil
}

func (a *computerApprovals) request(ctx context.Context, dir, name string, tick <-chan time.Time) error {
	approval, err := readApproval(dir, name)
	if err != nil {
		return nil
	}
	id, payload, err := approval.card()
	if err != nil {
		return publishComputerDecision(dir, approval.Nonce, "deny")
	}
	result, err := a.hub.ParkAgentPermission(a.task, a.runtime, id, payload)
	if err != nil {
		return publishComputerDecision(dir, approval.Nonce, "deny")
	}
	defer a.hub.CancelAgentPermission(a.task, a.runtime, id)
	current := func() bool {
		fresh, err := readApproval(dir, name)
		if err != nil {
			return false
		}
		freshID, _, err := fresh.card()
		return err == nil && freshID == id
	}
	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-tick:
			if !current() {
				return nil
			}
		case option := <-result:
			if ctx.Err() != nil || !current() {
				return nil
			}
			choice := "deny"
			if option != nil && (*option == "task" || *option == "always" && approval.persistent()) && (a.authorize == nil || a.authorize(ctx) == nil) {
				choice = *option
			}
			return publishComputerDecision(dir, approval.Nonce, choice)
		}
	}
}
