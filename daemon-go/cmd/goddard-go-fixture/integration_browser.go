package main

import (
	"errors"
	"os/exec"
	"runtime"
)

// Invoked only for a client-requested OAuth flow in the explicitly enabled
// fixture. It does not log the authorization URL or invoke a shell.
func openIntegrationBrowser(rawURL string) error {
	var cmd *exec.Cmd
	switch runtime.GOOS {
	case "darwin":
		cmd = exec.Command("/usr/bin/open", rawURL)
	case "linux":
		cmd = exec.Command("xdg-open", rawURL)
	case "windows":
		cmd = exec.Command("rundll32", "url.dll,FileProtocolHandler", rawURL)
	default:
		return errors.New("browser authorization unavailable")
	}
	if err := cmd.Start(); err != nil {
		return errors.New("browser authorization unavailable")
	}
	go func() { _ = cmd.Wait() }()
	return nil
}
