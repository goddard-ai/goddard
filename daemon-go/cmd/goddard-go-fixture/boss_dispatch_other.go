//go:build !darwin && !linux

package main

import (
	"context"
	"database/sql"
	"errors"
	"io"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func startFixtureBossDispatch(context.Context, *sql.DB, *storage.DataDirectoryOwner, *backend.StableRuntimeBackend, string, io.Writer) (func(), error) {
	return nil, errors.New("fixture Boss dispatch is unavailable on this platform")
}
