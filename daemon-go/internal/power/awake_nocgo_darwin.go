//go:build darwin && !cgo

package power

import (
	"fmt"
	"io"
	"os"
	"os/exec"
	"strconv"
)

func acquire(log io.Writer) func() {
	// Tie the helper to the daemon even on abnormal termination.
	cmd := exec.Command("/usr/bin/caffeinate", "-is", "-w", strconv.Itoa(os.Getpid()))
	cmd.Env = []string{}
	if err := cmd.Start(); err != nil {
		fmt.Fprintln(log, "could not acquire host sleep assertion:", err)
		return func() {}
	}
	return func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }
}
