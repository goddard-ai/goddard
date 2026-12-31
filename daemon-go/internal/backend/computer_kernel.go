package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A kernel belongs to one task runtime. The gate serializes requests on its
// private pipe. Generation cancellation must never wait behind a pipe write.
type computerKernel struct {
	authorize              func(context.Context) error
	cleanup                func()
	blobs                  *storage.BlobStore
	cwd, directory, helper string
	approvals              *computerApprovals
	command                func() *exec.Cmd
	gate                   chan struct{}
	mu                     sync.Mutex
	generation             chan struct{}
	closed                 bool
	conn                   *computerConnection // owned by gate
}

type computerConnection struct {
	cmd       *exec.Cmd
	in        io.WriteCloser
	out       io.ReadCloser
	responses *bufio.Scanner
}

func newComputerKernel(cwd, dir, helper, repl string) *computerKernel {
	return &computerKernel{cwd: cwd, directory: dir, helper: helper, command: func() *exec.Cmd { return exec.CommandContext(context.Background(), repl) }, gate: make(chan struct{}, 1), generation: make(chan struct{})}
}

func (k *computerKernel) current() <-chan struct{} {
	k.mu.Lock()
	defer k.mu.Unlock()
	return k.generation
}

func (k *computerKernel) cancel() { k.rotate(nil) }

func (k *computerKernel) rotate(expected <-chan struct{}) <-chan struct{} {
	k.mu.Lock()
	defer k.mu.Unlock()
	if expected != nil && expected != k.generation {
		return nil
	}
	if !k.closed {
		close(k.generation)
		k.generation = make(chan struct{})
	}
	return k.generation
}

func (k *computerKernel) invalidate() {
	k.mu.Lock()
	if !k.closed {
		k.closed = true
		close(k.generation)
	}
	k.mu.Unlock()
}

func (k *computerKernel) close() {
	k.invalidate()
	k.gate <- struct{}{}
	k.disconnect()
	if k.cleanup != nil {
		k.cleanup()
		k.cleanup = nil
	}
	<-k.gate
}

func (k *computerKernel) disconnect() {
	if c := k.conn; c != nil {
		k.conn = nil
		killProjectCommand(c.cmd)
		_ = c.out.Close()
		_ = c.in.Close()
		_ = c.cmd.Wait()
	}
}

func (k *computerKernel) connect() error {
	cmd := k.command()
	cmd.Dir = k.cwd
	// Do not let inherited daemon credentials or shared-session routing select
	// another task's kernel. The private helper owns the approval directory.
	for _, v := range os.Environ() {
		if !strings.HasPrefix(v, "GODDARD_") && !strings.HasPrefix(v, "WAKU_") {
			cmd.Env = append(cmd.Env, v)
		}
	}
	cmd.Env = append(cmd.Env, "GODDARD_COMPUTER_USE_SERVER="+k.helper, "GODDARD_COMPUTER_USE_PROCESS_DIRECTORY="+k.directory)
	prepareProjectCommand(cmd)
	in, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		_ = in.Close()
		return err
	}
	if err = cmd.Start(); err != nil {
		return err
	}
	scanner := bufio.NewScanner(out)
	scanner.Buffer(make([]byte, 4096), 32<<20)
	k.conn = &computerConnection{cmd: cmd, in: in, out: out, responses: scanner}
	return nil
}

func (c *computerConnection) exchange(request []byte, id string) (json.RawMessage, error) {
	if _, err := c.in.Write(append(request, '\n')); err != nil {
		return nil, errors.New("computer-use kernel input disconnected")
	}
	if !c.responses.Scan() {
		if errors.Is(c.responses.Err(), bufio.ErrTooLong) {
			return nil, errors.New("kernel response exceeds 32 MB")
		}
		return nil, errors.New("computer-use kernel output disconnected before a response; kernel state was lost")
	}
	var response struct {
		ID            string
		Error, Result json.RawMessage
	}
	if json.Unmarshal(c.responses.Bytes(), &response) != nil || response.ID != id {
		return nil, errors.New("unexpected computer-use response id")
	}
	if response.Error != nil {
		return nil, errors.New("computer-use kernel rejected the request")
	}
	if response.Result == nil {
		return nil, errors.New("kernel returned no result")
	}
	return response.Result, nil
}

// A multi-step run retains its starting generation across all calls. A reset
// invalidates both outstanding work and any follow-up action from that run.
func (k *computerKernel) call(ctx context.Context, generation <-chan struct{}, code *string, timeout *uint64, title *string) (json.RawMessage, error) {
	return k.invoke(ctx, generation, code, timeout, title, false)
}

func (k *computerKernel) invoke(ctx context.Context, generation <-chan struct{}, code *string, timeout *uint64, title *string, private bool) (json.RawMessage, error) {
	ms := uint64(300000)
	if code == nil {
		generation = k.rotate(generation)
		ms = 10000
	}
	if timeout != nil {
		ms = *timeout
	}
	if generation == nil || generation != k.current() {
		return nil, errors.New("computer-use run was cancelled")
	}
	if ms < 1 || ms > 300000 {
		return nil, errors.New("timeout_ms must be between 1 and 300000")
	}
	if code != nil && len(*code) > 1<<20 {
		return nil, errors.New("JavaScript exceeds 1 MB")
	}
	deadline := time.Now().Add(time.Duration(ms) * time.Millisecond)
	ctx, stop := context.WithDeadline(ctx, deadline)
	defer stop()
	check := func() error {
		select {
		case <-generation:
			return errors.New("computer-use run was cancelled")
		default:
		}
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return fmt.Errorf("computer-use request timed out after %d ms (including queue wait)", ms)
		}
		return ctx.Err()
	}
	select {
	case k.gate <- struct{}{}:
		defer func() { <-k.gate }()
	case <-generation:
		return nil, check()
	case <-ctx.Done():
		return nil, check()
	}
	if err := check(); err != nil {
		return nil, err
	}
	if k.authorize != nil {
		if err := k.authorize(ctx); err != nil {
			k.disconnect()
			return nil, errComputerUnavailable
		}
	}
	if _, err := os.Lstat(filepath.Join(k.directory, "computer-use-disabled")); !os.IsNotExist(err) {
		return nil, errors.New("computer use is disabled")
	}
	if k.conn == nil {
		if err := k.connect(); err != nil {
			return nil, err
		}
	}
	if err := check(); err != nil {
		return nil, err
	}
	id, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	name := "js_reset"
	args := map[string]any{}
	if code != nil {
		name = "js"
		args["code"] = *code
		args["timeout_ms"] = max(1, time.Until(deadline).Milliseconds())
		if title != nil {
			args["title"] = *title
		}
	}
	data, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": map[string]any{"name": name, "arguments": args}})
	if err != nil {
		return nil, err
	}
	if k.approvals != nil && code != nil {
		stopWatching, err := k.approvals.watch(ctx, k.directory)
		if err != nil {
			return nil, err
		}
		defer stopWatching()
	}
	type reply struct {
		value json.RawMessage
		err   error
	}
	done := make(chan reply, 1)
	go func(c *computerConnection) {
		if err := check(); err != nil {
			done <- reply{err: err}
			return
		}
		v, e := c.exchange(data, id)
		done <- reply{v, e}
	}(k.conn)
	var result reply
	// A single script may perform multiple operations. Stop an in-flight
	// employee call if the controlling assignment disappears mid-script.
	var recheck <-chan time.Time
	if k.authorize != nil {
		ticker := time.NewTicker(time.Second)
		defer ticker.Stop()
		recheck = ticker.C
	}
wait:
	for {
		select {
		case result = <-done:
		case <-ctx.Done():
		case <-generation:
		case <-recheck:
			if k.authorize(ctx) == nil {
				continue wait
			}
			result.err = errComputerUnavailable
		}
		break
	}
	if err := check(); err != nil {
		result.err = err
	}
	if result.err != nil {
		// A lost response can mean an action already ran. Never retry it.
		k.disconnect()
		return nil, result.err
	}
	if private {
		// Browser arguments may contain supplied form values. The activity
		// records the operation without copying page data or generated code.
		var status struct{ IsError bool }
		_ = json.Unmarshal(result.value, &status)
		summary, _ := json.Marshal(map[string]bool{"isError": status.IsError})
		if _, err := k.finish(id, title, map[string]any{}, summary); err != nil {
			return nil, err
		}
		return result.value, nil
	}
	return k.finish(id, title, args, result.value)
}
