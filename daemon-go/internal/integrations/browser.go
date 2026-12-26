package integrations

import (
	"errors"
	"net/url"
	"os/exec"
	"runtime"
)

// OpenAuthorizationBrowser opens the browser for a client-requested flow.
func OpenAuthorizationBrowser(rawURL string) error {
	target, err := url.Parse(rawURL)
	if err != nil || target.Host == "" || (target.Scheme != "https" && target.Scheme != "http") {
		return errors.New("invalid integration authorization URL")
	}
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
