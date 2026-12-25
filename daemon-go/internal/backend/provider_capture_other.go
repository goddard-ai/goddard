//go:build !darwin && !linux

package backend

import (
	"context"
	"errors"
)

func captureProviderShellFile(context.Context, string, []string, string, []string) ([]byte, error) {
	return nil, errors.New("provider shell capture is unavailable")
}
