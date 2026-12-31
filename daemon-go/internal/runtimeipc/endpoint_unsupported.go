//go:build !darwin && !linux

package runtimeipc

import (
	"context"
	"errors"
	"os"
)

type HostStart struct {
	Root       string
	Controller string
	Endpoint   Endpoint
	Spawned    *os.Process
}

func EnsureHost(context.Context, string, string, string, HostExecutables) (HostStart, error) {
	return HostStart{}, errors.New("runtime host startup is unavailable on this platform")
}

func ReadEndpoint(string) (Endpoint, error) {
	return Endpoint{}, errors.New("runtime endpoint verification is unavailable on this platform")
}
