//go:build darwin || linux

package backend

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"syscall"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

// captureProviderShellFile uses a private FIFO so capture bytes never occupy
// disk. Nonblocking reads tolerate a shell that has not opened the FIFO yet;
// exceeding the limit cancels the process group.
func captureProviderShellFile(ctx context.Context, shell string, args []string, script string, extra []string) ([]byte, error) {
	dir, err := os.MkdirTemp("", ".goddard-shell-*")
	if err != nil {
		return nil, errors.New("provider shell capture is unavailable")
	}
	defer os.RemoveAll(dir)
	path := filepath.Join(dir, "capture")
	if err := syscall.Mkfifo(path, 0600); err != nil {
		return nil, errors.New("provider shell capture is unavailable")
	}
	fd, err := syscall.Open(path, syscall.O_RDONLY|syscall.O_NONBLOCK|syscall.O_CLOEXEC, 0)
	if err != nil {
		return nil, errors.New("provider shell capture is unavailable")
	}
	defer syscall.Close(fd)
	childCtx, cancel := context.WithCancel(ctx)
	defer cancel()
	shellDone := make(chan struct{})
	type captured struct {
		data []byte
		err  error
	}
	readDone := make(chan captured, 1)
	go func() {
		ticker := time.NewTicker(5 * time.Millisecond)
		defer ticker.Stop()
		buf := make([]byte, 32<<10)
		var data []byte
		finished := false
		for {
			n, err := syscall.Read(fd, buf)
			if n > 0 {
				if len(data)+n > shellSnapshotLimit {
					cancel()
					readDone <- captured{err: errors.New("provider shell capture is too large")}
					return
				}
				data = append(data, buf[:n]...)
				continue
			}
			if errors.Is(err, syscall.EINTR) {
				continue
			}
			if err != nil && !errors.Is(err, syscall.EAGAIN) {
				cancel()
				readDone <- captured{err: err}
				return
			}
			if finished && err == nil {
				readDone <- captured{data: data}
				return
			}
			if finished {
				select {
				case <-ctx.Done():
					readDone <- captured{err: ctx.Err()}
					return
				case <-ticker.C:
					continue
				}
			}
			select {
			case <-shellDone:
				finished = true
			case <-ctx.Done():
				readDone <- captured{err: ctx.Err()}
				return
			case <-ticker.C:
			}
		}
	}()
	argv := append(append(append([]string(nil), args...), script), extra...)
	cmd := exec.CommandContext(childCtx, shell, argv...)
	cmd.Env = append(os.Environ(), "GODDARD_SHELL_ENV_CAPTURE_FILE="+path, "DISABLE_AUTO_UPDATE=true", "ZSH_TMUX_AUTOSTARTED=true", "ZSH_TMUX_AUTOSTART=false")
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	err = subprocess.Run(childCtx, cmd, "shell:env")
	if cmd.Process != nil {
		killProjectCommand(cmd)
	}
	close(shellDone)
	output := <-readDone
	if err != nil || ctx.Err() != nil || output.err != nil || len(output.data) > shellSnapshotLimit {
		return nil, errors.New("provider shell capture failed")
	}
	return output.data, nil
}
