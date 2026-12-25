//go:build !unix

package runtimeipc

import (
	"context"
	"errors"
	"os"
)

func (*SharedController) LockAgentAskPublication(context.Context) (*os.File, error) {
	return nil, errors.New("agent question publication is unavailable on this platform")
}
