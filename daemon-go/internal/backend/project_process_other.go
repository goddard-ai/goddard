//go:build !darwin && !linux

package backend

import "os/exec"

func prepareProjectCommand(cmd *exec.Cmd) {}
func killProjectCommand(cmd *exec.Cmd)    { _ = cmd.Process.Kill() }
