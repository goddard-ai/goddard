//go:build darwin || linux

package backend

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	goruntime "runtime"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"github.com/creack/pty"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const terminalTailLimit = 256 << 10

type TerminalBackend struct {
	Hub        *transport.Hub
	Fallback   transport.RequestBackend
	TaskExists func(string) bool
	Scripts    string

	mu      sync.Mutex
	entries map[string]*terminalEntry
	closed  bool
	readers sync.WaitGroup
}

type terminalEntry struct {
	runtime, owner, cwd string
	file                *os.File
	cmd                 *exec.Cmd
	script              string
	tail                []byte
}

func (b *TerminalBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	_ = json.Unmarshal(fields["type"], &kind)
	switch kind {
	case "openTerminal", "openCommandTerminal", "writeTerminal", "resizeTerminal", "closeTerminal":
	default:
		return b.Fallback.Handle(ctx, request, agent)
	}
	target := transport.SubscriptionFromContext(ctx)
	if agent != "" || target == nil {
		return nil, errors.New("a connected client is required for terminal operations")
	}
	session, err := wireuuid.Normalize(request.SessionID)
	if err != nil || session == nilTask {
		return nil, errors.New("invalid terminal session ID")
	}
	runtime, err := wireuuid.Normalize(request.RuntimeID)
	if err != nil || runtime == nilTask {
		return nil, errors.New("invalid terminal runtime ID")
	}

	var dimensions struct {
		Cols, Rows *uint16
	}
	if kind == "openTerminal" || kind == "openCommandTerminal" || kind == "resizeTerminal" {
		if json.Unmarshal(request.Command, &dimensions) != nil || dimensions.Cols == nil || dimensions.Rows == nil {
			return nil, errors.New("terminal dimensions are required")
		}
	}
	ack := json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)
	if kind == "openTerminal" || kind == "openCommandTerminal" {
		return ack, b.open(request.Command, kind, session, runtime, target, terminalSize(*dimensions.Cols, *dimensions.Rows))
	}

	var input []byte
	if kind == "writeTerminal" {
		fields, err := exactObject(request.Command, "type", "data")
		if err != nil {
			return nil, err
		}
		var data *string
		if json.Unmarshal(fields["data"], &data) != nil || data == nil {
			return nil, errors.New("terminal data is required")
		}
		input, err = base64.StdEncoding.DecodeString(*data)
		if err != nil {
			return nil, errors.New("invalid base64 terminal input")
		}
	}
	b.mu.Lock()
	entry := b.entries[session]
	if entry != nil && entry.runtime != runtime {
		b.mu.Unlock()
		return nil, errors.New("terminal belongs to a different runtime")
	}
	if kind == "closeTerminal" {
		if entry != nil {
			b.removeLocked(session, entry)
		}
		b.mu.Unlock()
		return ack, nil
	}
	if entry == nil {
		b.mu.Unlock()
		return nil, errors.New("terminal is not running")
	}
	if !b.Hub.TerminalOwnedBy(session, target) {
		if !b.Hub.ClaimTerminal(session, runtime, target, entry.tail) {
			b.mu.Unlock()
			return nil, errors.New("terminal connection has closed")
		}
		entry.tail = nil
	}
	if kind == "resizeTerminal" {
		err := resizeTerminal(entry.file, terminalSize(*dimensions.Cols, *dimensions.Rows))
		b.mu.Unlock()
		return ack, err
	}
	b.mu.Unlock()
	if kind == "writeTerminal" {
		_ = entry.file.SetWriteDeadline(time.Now().Add(time.Second))
		_, err = entry.file.Write(input)
	}
	return ack, err
}

// Calling File.Fd for resize can switch the PTY to blocking mode.
func resizeTerminal(file *os.File, size *pty.Winsize) error {
	raw, err := file.SyscallConn()
	if err != nil {
		return err
	}
	var ioctlErr syscall.Errno
	err = raw.Control(func(fd uintptr) {
		_, _, ioctlErr = syscall.Syscall(syscall.SYS_IOCTL, fd, syscall.TIOCSWINSZ, uintptr(unsafe.Pointer(size)))
	})
	if err != nil {
		return err
	}
	if ioctlErr != 0 {
		return ioctlErr
	}
	return nil
}

func nonblockingTerminal(file *os.File) error {
	raw, err := file.SyscallConn()
	if err != nil {
		return err
	}
	var flagErr error
	err = raw.Control(func(fd uintptr) { flagErr = syscall.SetNonblock(int(fd), true) })
	return errors.Join(err, flagErr)
}

func terminalSize(cols, rows uint16) *pty.Winsize {
	cols, rows = max(cols, 2), max(rows, 1)
	return &pty.Winsize{Cols: cols, Rows: rows,
		X: uint16(min(uint32(cols)*8, 65535)), Y: uint16(min(uint32(rows)*16, 65535))}
}

func (b *TerminalBackend) open(raw json.RawMessage, kind, session, runtime string, target *transport.Subscription, size *pty.Winsize) error {
	fields, err := exactObject(raw, "type", "cwd", "cols", "rows", "owner", "command")
	if err != nil {
		return err
	}
	var options struct {
		Cwd     string
		Owner   string
		Command *storage.CustomCommandSetting
	}
	if err := json.Unmarshal(raw, &options); err != nil {
		return err
	}
	if !filepath.IsAbs(options.Cwd) {
		return errors.New("terminal working directory must be absolute")
	}
	cwd, err := filepath.EvalSymlinks(options.Cwd)
	if err != nil {
		return err
	}
	if options.Owner != "" {
		options.Owner, err = wireuuid.Normalize(options.Owner)
		if err != nil {
			return err
		}
	}
	if kind == "openCommandTerminal" {
		var command struct {
			ID     string
			Script *string
		}
		if err := json.Unmarshal(fields["command"], &command); err != nil || command.Script == nil {
			return errors.New("custom terminal command and script are required")
		}
		if _, err := wireuuid.Normalize(command.ID); err != nil {
			return errors.New("invalid custom terminal command ID")
		}
	} else {
		options.Command = nil
	}
	shell := terminalShell(options.Command)
	if _, err := exec.LookPath(shell); err != nil {
		return err
	}

	b.mu.Lock()
	defer b.mu.Unlock()
	if b.closed {
		return errors.New("daemon terminals are shutting down")
	}
	if options.Owner != "" && b.TaskExists != nil && !b.TaskExists(options.Owner) {
		return errors.New("terminal owner task does not exist")
	}
	entry := &terminalEntry{runtime: runtime, cwd: cwd, owner: options.Owner}
	var startup string
	if options.Command != nil {
		entry.script, startup, err = b.commandScript(shell, options.Command)
		if err != nil {
			return err
		}
	}
	entry.cmd = exec.Command(shell, terminalShellArgs(shell)...)
	entry.cmd.Dir = cwd
	entry.cmd.Env = append(os.Environ(), "TERM=xterm-256color", "COLORTERM=truecolor")
	entry.file, err = pty.StartWithSize(entry.cmd, size)
	if err != nil {
		if entry.script != "" {
			_ = os.Remove(entry.script)
		}
		return err
	}
	if err := nonblockingTerminal(entry.file); err != nil {
		entry.stop()
		_ = entry.cmd.Wait()
		return err
	}
	if startup != "" {
		_ = entry.file.SetWriteDeadline(time.Now().Add(time.Second))
		if _, err := entry.file.WriteString(startup + "\n"); err != nil {
			entry.stop()
			_ = entry.cmd.Wait()
			return err
		}
	}
	if previous := b.entries[session]; previous != nil {
		b.removeLocked(session, previous)
	}
	b.Hub.BeginRuntime(session, runtime)
	if !b.Hub.ClaimTerminal(session, runtime, target, nil) {
		b.Hub.EndRuntime(session, &runtime)
		entry.stop()
		_ = entry.cmd.Wait()
		return errors.New("terminal connection has closed")
	}
	if b.entries == nil {
		b.entries = make(map[string]*terminalEntry)
	}
	b.entries[session] = entry
	b.readers.Add(1)
	go b.read(session, entry)
	return nil
}

func terminalShell(command *storage.CustomCommandSetting) string {
	if command != nil && command.Shell != nil {
		if shell := strings.TrimSpace(*command.Shell); shell != "" {
			return shell
		}
	}
	account, _ := accountDefaultShell()
	for _, shell := range providerShellCandidates(account, os.Getenv("SHELL"), goruntime.GOOS) {
		if info, err := os.Stat(shell); err == nil && info.Mode().IsRegular() {
			return shell
		}
	}
	return "/bin/sh"
}

func (b *TerminalBackend) commandScript(shell string, command *storage.CustomCommandSetting) (string, string, error) {
	pattern := "terminal-command-*"
	switch terminalShellFamily(shell) {
	case "nu":
		pattern += ".nu"
	case "powershell":
		pattern += ".ps1"
	}
	if err := os.MkdirAll(b.Scripts, 0700); err != nil {
		return "", "", err
	}
	file, err := os.CreateTemp(b.Scripts, pattern)
	if err != nil {
		return "", "", err
	}
	path := file.Name()
	_, writeErr := file.WriteString(command.Script)
	if err := errors.Join(writeErr, file.Close()); err != nil {
		_ = os.Remove(path)
		return "", "", err
	}
	return path, terminalSourceLine(shell, path, command.CloseOnSuccess), nil
}

func terminalShellFamily(shell string) string {
	name := strings.ToLower(filepath.Base(shell))
	switch {
	case name == "nu" || name == "nu.exe":
		return "nu"
	case strings.HasPrefix(name, "pwsh") || strings.HasPrefix(name, "powershell"):
		return "powershell"
	case strings.HasPrefix(name, "fish"):
		return "fish"
	default:
		return "posix"
	}
}

func terminalShellArgs(shell string) []string {
	if terminalShellFamily(shell) == "powershell" {
		return []string{"-Login", "-NoLogo"}
	}
	return []string{"-l"}
}

// Keep the launch interactive so sourced functions and directories stay in
// the shell. The client consumes the OSC 2 title as the command result.
func terminalSourceLine(shell, path string, closeOnSuccess bool) string {
	const title = "goddard-command-exit:"
	quoted := "'" + strings.ReplaceAll(path, "'", "'\\''") + "'"
	report := `printf '\033]2;` + title + `%s\033\\' `
	switch terminalShellFamily(shell) {
	case "nu":
		quoted := strconv.Quote(path)
		line := "open --raw " + quoted + "; source " + quoted
		prefix := `print --no-newline $"(char esc)]2;` + title
		suffix := `(char esc)\\"`
		if closeOnSuccess {
			return line + "; let term_status = $env.LAST_EXIT_CODE; " + prefix + "($term_status)" + suffix + "; if $term_status == 0 { exit }"
		}
		return line + "; " + prefix + "($env.LAST_EXIT_CODE)" + suffix
	case "powershell":
		quoted := "'" + strings.ReplaceAll(path, "'", "''") + "'"
		line := "Get-Content -LiteralPath " + quoted + "; . " + quoted
		prefix := `[Console]::Write("$([char]27)]2;` + title
		suffix := `$([char]27)\")`
		if closeOnSuccess {
			return line + "; $term_ok = $?; " + prefix + "$([int](-not $term_ok))" + suffix + "; if ($term_ok) { exit }"
		}
		return line + "; " + prefix + "$([int](-not $?))" + suffix
	case "fish":
		quoted := "'" + strings.NewReplacer(`\`, `\\`, "'", `\'`).Replace(path) + "'"
		line := "cat " + quoted + "; source " + quoted
		if closeOnSuccess {
			return line + "; set term_status $status; " + report + "$term_status; [ $term_status -eq 0 ] && exit"
		}
		return line + "; " + report + "$status"
	default:
		line := "cat " + quoted + "; . " + quoted
		if closeOnSuccess {
			return line + `; term_status=$?; ` + report + `"$term_status"; [ "$term_status" -eq 0 ] && exit`
		}
		return line + "; " + report + `"$?"`
	}
}

func (b *TerminalBackend) read(session string, entry *terminalEntry) {
	defer b.readers.Done()
	buffer := make([]byte, 32<<10)
	for {
		n, err := entry.file.Read(buffer)
		b.mu.Lock()
		if b.entries[session] != entry {
			b.mu.Unlock()
			break
		}
		if n > 0 {
			excess := max(0, len(entry.tail)+n-terminalTailLimit)
			copy(entry.tail, entry.tail[excess:])
			entry.tail = append(entry.tail[:len(entry.tail)-excess], buffer[:n]...)
			payload, _ := json.Marshal(map[string]string{"data": base64.StdEncoding.EncodeToString(buffer[:n])})
			b.Hub.EmitTerminal(session, entry.runtime, transport.DriverEvent{Kind: "terminalOutput", Payload: payload})
		}
		if err == nil || errors.Is(err, syscall.EAGAIN) || errors.Is(err, syscall.EINTR) {
			b.mu.Unlock()
			if err != nil {
				time.Sleep(4 * time.Millisecond)
			}
			continue
		}
		event := transport.DriverEvent{Kind: "terminalExited", Payload: json.RawMessage("null")}
		if !errors.Is(err, io.EOF) && !errors.Is(err, syscall.EIO) {
			event.Kind = "terminalError"
			event.Payload, _ = json.Marshal(err.Error())
		}
		b.Hub.EmitTerminal(session, entry.runtime, event)
		b.removeLocked(session, entry)
		b.mu.Unlock()
		break
	}
	_ = entry.cmd.Wait()
}

func (entry *terminalEntry) stop() {
	// The PTY shell leads its own session. Closing the master also hangs up
	// the foreground job, which may have a different process group.
	_ = syscall.Kill(-entry.cmd.Process.Pid, syscall.SIGHUP)
	_ = entry.file.Close()
	_ = entry.cmd.Process.Kill()
	if entry.script != "" {
		_ = os.Remove(entry.script)
	}
}

func (b *TerminalBackend) removeLocked(session string, entry *terminalEntry) {
	delete(b.entries, session)
	b.Hub.ReleaseTerminal(session)
	b.Hub.EndRuntime(session, &entry.runtime)
	entry.stop()
}

func (b *TerminalBackend) Retire(tasks []string, workspace string) {
	if workspace != "" {
		workspace = filepath.Clean(workspace)
		if resolved, err := filepath.EvalSymlinks(workspace); err == nil {
			workspace = resolved
		}
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	for session, entry := range b.entries {
		inWorkspace := workspace != "" && (entry.cwd == workspace || strings.HasPrefix(entry.cwd, workspace+string(filepath.Separator)))
		for _, task := range tasks {
			if entry.owner == task {
				inWorkspace = true
				break
			}
		}
		if inWorkspace {
			b.removeLocked(session, entry)
		}
	}
}

func (b *TerminalBackend) Count() int {
	b.mu.Lock()
	defer b.mu.Unlock()
	return len(b.entries)
}

func (b *TerminalBackend) Close() {
	b.mu.Lock()
	b.closed = true
	for session, entry := range b.entries {
		b.removeLocked(session, entry)
	}
	b.mu.Unlock()
	b.readers.Wait()
}

func (b *TerminalBackend) TryCount() (int, bool) {
	if !b.mu.TryLock() {
		return 0, false
	}
	defer b.mu.Unlock()
	return len(b.entries), true
}
