//go:build darwin

package storage

import (
	"context"
	"errors"
	"os/exec"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

const keychainService = "ai.goddard.integrations"

type macSecretKeychain struct{}

func platformSecretKeychain() secretKeychain { return macSecretKeychain{} }

// security -i reads the command from stdin, keeping credential values out of
// argv and the process list. The quoting matches the Rust daemon.
func securityQuote(value string) string {
	return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`).Replace(value) + `"`
}

func securityCommand(ctx context.Context, command string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, "/usr/bin/security", "-i")
	cmd.Stdin = strings.NewReader(command)
	out, err := subprocess.Output(ctx, cmd, "security:-i")
	if err != nil {
		return nil, errors.New("credential store is unavailable")
	}
	return out, nil
}

func (macSecretKeychain) read(ctx context.Context, key string) (string, bool) {
	out, err := securityCommand(ctx, "find-generic-password -s "+securityQuote(keychainService)+" -a "+securityQuote(key)+" -w\n")
	if err != nil {
		return "", false
	}
	value := strings.TrimSpace(string(out))
	return value, value != ""
}
func (macSecretKeychain) store(ctx context.Context, key, value string) error {
	_, err := securityCommand(ctx, "add-generic-password -U -s "+securityQuote(keychainService)+" -a "+securityQuote(key)+" -w "+securityQuote(value)+"\n")
	return err
}
func (macSecretKeychain) remove(ctx context.Context, key string) {
	_, _ = securityCommand(ctx, "delete-generic-password -s "+securityQuote(keychainService)+" -a "+securityQuote(key)+"\n")
}
