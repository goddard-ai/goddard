//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"errors"
	"io"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func startFixtureBossDispatch(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, binary string, stderr io.Writer) (func(), error) {
	broker, err := resourcebroker.New(filepath.Join(owner.Root(), "fixture-resource-broker"))
	if err != nil {
		return nil, err
	}
	return startup.StartBossDispatch(ctx, db, owner, runtime, startup.BossDispatchConfig{
		ReadSettings:  func() ([]byte, error) { return []byte("{}"), nil },
		Broker:        broker,
		ValidatePath:  func(path string) (string, error) { return fixtureBossPath(owner.Root(), path) },
		ResolveBinary: func(context.Context, string) (string, error) { return binary, nil },
		Summon: func(gate *boss.PromptAuthorityGate, wake func()) *backend.BossSummonBackend {
			return startup.BossSummon(db, runtime, gate, broker, wake, func(path string) (string, error) { return fixtureBossPath(owner.Root(), path) })
		},
	}, stderr)
}

func fixtureBossPath(root, path string) (string, error) {
	if !filepath.IsAbs(path) {
		return "", errors.New("fixture Boss workspace must be absolute")
	}
	root, err := filepath.EvalSymlinks(root)
	if err != nil {
		return "", err
	}
	path, err = filepath.EvalSymlinks(path)
	if err != nil {
		return "", err
	}
	relative, err := filepath.Rel(root, path)
	if err != nil || relative == "." || relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
		return "", errors.New("fixture Boss workspace must be inside the marked data directory")
	}
	return path, nil
}
