package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"os/exec"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type codexForkReply struct {
	ID     *uint64         `json:"id"`
	Method string          `json:"method"`
	Result json.RawMessage `json:"result"`
	Error  *struct {
		Code    int    `json:"code"`
		Message string `json:"message"`
	} `json:"error"`
}

var errCodexMethodNotFound = errors.New("Codex app-server method unavailable")

func forkCodexConversation(parent context.Context, binary, cwd, thread string, omit uint64) (string, error) {
	if omit == math.MaxUint64 {
		return "", errors.New("too many Codex turns requested")
	}
	var reply struct{ Thread struct{ ID string } }
	err := withCodexServer(parent, binary, cwd, nil, func(call codexCall) error {
		last, err := codexForkBoundary(call, thread, omit+1)
		if err != nil {
			return err
		}

		if err := call("thread/fork", map[string]any{
			"threadId": thread, "lastTurnId": last, "cwd": cwd, "excludeTurns": true, "deferGoalContinuation": true,
		}, &reply); err != nil {
			return err
		}
		if reply.Thread.ID == "" || reply.Thread.ID == thread {
			return errors.New("Codex returned no independent forked thread")
		}
		return nil
	})
	if err != nil {
		return "", err
	}
	return reply.Thread.ID, nil
}

type codexCall func(string, map[string]any, any) error

func withCodexServer(parent context.Context, binary, cwd string, env []string, operation func(codexCall) error) error {
	ctx, cancel := context.WithTimeout(parent, 20*time.Second)
	defer cancel()
	releasePermit, permitErr := subprocess.Acquire(ctx, "codex:app-server")
	if permitErr != nil {
		return permitErr
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, "app-server", "--stdio")
	cmd.Env = env
	cmd.Dir, cmd.Stderr = cwd, io.Discard
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		_ = stdin.Close()
		return err
	}
	if err := cmd.Start(); err != nil {
		return err
	}
	replies := make(chan codexForkReply, 1)
	readResult := make(chan error, 1)
	drain := make(chan struct{})
	go func() {
		defer close(replies)
		scanner := bufio.NewScanner(stdout)
		scanner.Buffer(make([]byte, 4096), 32*1024*1024)
		for scanner.Scan() {
			var reply codexForkReply
			if json.Unmarshal(scanner.Bytes(), &reply) != nil || reply.Method != "" || reply.ID == nil {
				continue
			}
			select {
			case replies <- reply:
			case <-drain:
			case <-ctx.Done():
				readResult <- ctx.Err()
				return
			}
		}
		readResult <- scanner.Err()
	}()
	waited := false
	defer func() {
		if !waited {
			cancel()
			_ = stdin.Close()
			killProjectCommand(cmd)
			_ = cmd.Wait()
		}
	}()
	encoder := json.NewEncoder(stdin)
	var next uint64
	call := func(method string, params map[string]any, result any) error {
		id := next
		next++
		if err := encoder.Encode(map[string]any{"id": id, "method": method, "params": params}); err != nil {
			return err
		}
		for {
			select {
			case <-ctx.Done():
				return ctx.Err()
			case reply, ok := <-replies:
				if !ok {
					return errors.New("Codex app-server disconnected before its session reply")
				}
				if *reply.ID != id {
					continue
				}
				if reply.Error != nil {
					if reply.Error.Code == -32601 {
						return errCodexMethodNotFound
					}
					return fmt.Errorf("Codex rejected the session request: %s", reply.Error.Message)
				}
				if result != nil {
					return json.Unmarshal(reply.Result, result)
				}
				return nil
			}
		}
	}
	if err := call("initialize", map[string]any{
		"clientInfo":   map[string]string{"name": "waku", "title": "Goddard", "version": "0.1.0"},
		"capabilities": map[string]bool{"experimentalApi": true},
	}, nil); err != nil {
		return err
	}
	if err := encoder.Encode(map[string]any{"method": "initialized", "params": map[string]any{}}); err != nil {
		return err
	}
	if err := operation(call); err != nil {
		return err
	}
	close(drain)
	if err := stdin.Close(); err != nil {
		return err
	}
	select {
	case <-ctx.Done():
		return ctx.Err()
	case err := <-readResult:
		if err != nil {
			return err
		}
	}
	// A reply is insufficient: EOF lets the subprocess flush its session
	// writer before any other process resumes the new thread.
	err = cmd.Wait()
	waited = true
	if err != nil {
		return err
	}
	return nil
}

func codexForkBoundary(call func(string, map[string]any, any) error, thread string, turns uint64) (string, error) {
	type turn struct{ ID string }
	var cursor *string
	seen := make(map[string]bool)
	remaining := turns
	for {
		var page struct {
			Data       []turn
			NextCursor string
		}
		err := call("thread/turns/list", map[string]any{
			"threadId": thread, "sortDirection": "desc", "itemsView": "notLoaded",
			"limit": min(remaining, 100), "cursor": cursor,
		}, &page)
		if errors.Is(err, errCodexMethodNotFound) {
			var history struct{ Thread struct{ Turns []turn } }
			if err := call("thread/read", map[string]any{"threadId": thread, "includeTurns": true}, &history); err != nil {
				return "", err
			}
			if length := uint64(len(history.Thread.Turns)); length >= turns {
				if id := history.Thread.Turns[length-turns].ID; id != "" {
					return id, nil
				}
			}
			return "", errors.New("Codex has no completed turn at that response")
		}
		if err != nil {
			return "", err
		}
		if uint64(len(page.Data)) >= remaining {
			if id := page.Data[remaining-1].ID; id != "" {
				return id, nil
			}
			return "", errors.New("Codex returned a turn without an ID")
		}
		if len(page.Data) == 0 || page.NextCursor == "" {
			return "", errors.New("Codex has fewer turns than the requested fork")
		}
		if seen[page.NextCursor] {
			return "", errors.New("Codex repeated a turn-page cursor")
		}
		seen[page.NextCursor] = true
		cursor = &page.NextCursor
		remaining -= uint64(len(page.Data))
	}
}
