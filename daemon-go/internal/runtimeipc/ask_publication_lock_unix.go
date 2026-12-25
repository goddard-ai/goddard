//go:build unix

package runtimeipc

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"time"
)

// LockAgentAskPublication serializes the durable owner change and publication
// across daemon processes sharing this private runtime namespace. The caller
// closes the returned file after the card has been published or abandoned.
func (c *SharedController) LockAgentAskPublication(ctx context.Context) (*os.File, error) {
	if c == nil || ctx == nil {
		return nil, errors.New("agent question publication is unavailable")
	}
	c.mu.Lock()
	stopped, root := c.stopped, c.root
	c.mu.Unlock()
	if stopped || root == "" {
		return nil, errors.New("runtime controller is stopped")
	}
	fd, err := syscall.Open(filepath.Join(root, "agent-ask-publication.lock"), syscall.O_CREAT|syscall.O_RDWR|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0600)
	if err != nil {
		return nil, errors.New("agent question publication lock is unavailable")
	}
	file := os.NewFile(uintptr(fd), "agent-ask-publication.lock")
	fail := func(err error) (*os.File, error) { _ = file.Close(); return nil, err }
	var st syscall.Stat_t
	if syscall.Fstat(fd, &st) != nil || st.Mode&syscall.S_IFMT != syscall.S_IFREG || st.Mode&0077 != 0 || int(st.Uid) != os.Geteuid() {
		return fail(errors.New("invalid agent question publication lock"))
	}
	for {
		if err := ctx.Err(); err != nil {
			return fail(err)
		}
		err = syscall.Flock(fd, syscall.LOCK_EX|syscall.LOCK_NB)
		if err == nil {
			return file, nil
		}
		if !errors.Is(err, syscall.EWOULDBLOCK) && !errors.Is(err, syscall.EAGAIN) && !errors.Is(err, syscall.EINTR) {
			return fail(errors.New("agent question publication lock failed"))
		}
		timer := time.NewTimer(10 * time.Millisecond)
		select {
		case <-ctx.Done():
			timer.Stop()
			return fail(ctx.Err())
		case <-timer.C:
		}
	}
}
