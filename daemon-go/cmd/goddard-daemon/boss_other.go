//go:build !darwin && !linux

package main

import (
	"context"
	"errors"
	"io"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
)

func startBoss(context.Context, *startup.State, *backend.StableRuntimeBackend, *backend.FixtureProviderProbeBackend, string, string, func() ([]byte, error), io.Writer) (func(), error) {
	return nil, errors.New("Boss dispatch is unavailable on this platform")
}

func configureLocalAgents(context.Context, *startup.State, *backend.StableRuntimeBackend, *backend.CandidateSettingsBackend, string, string, string, io.Writer) error {
	return nil
}
