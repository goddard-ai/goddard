//go:build !darwin && !linux

package storage

import (
	"context"
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func (m *StableRuntimeManager) holdIngressResource(context.Context, *runtimeipc.SharedController, string, string, string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage) (func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
	return nil, nil, false
}
