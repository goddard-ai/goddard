//go:build unix

// Package storage holds the daemon's persistent-data primitives.
package storage

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

// LockDataDirectory holds the same advisory lock as the Rust daemon. Close the
// returned file only after every store using this directory has stopped.
func LockDataDirectory(directory string, logf func(string, ...any)) (*os.File, error) {
	return lockDataDirectory(directory, logf, 10*time.Second, 150*time.Millisecond)
}
func lockDataDirectory(directory string, logf func(string, ...any), wait, retry time.Duration) (*os.File, error) {
	if err := os.MkdirAll(directory, 0755); err != nil {
		return nil, err
	}
	path := filepath.Join(directory, "daemon.lock")
	file, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE, 0666)
	if err != nil {
		return nil, fmt.Errorf("could not open the Goddard data-directory lock: %w", err)
	}
	success := false
	defer func() {
		if !success {
			_ = file.Close()
		}
	}()
	deadline := time.Now().Add(wait)
	announced := false
	for {
		err = syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
		if err == nil {
			break
		}
		if !errors.Is(err, syscall.EWOULDBLOCK) && !errors.Is(err, syscall.EAGAIN) {
			return nil, fmt.Errorf("could not lock the Goddard data directory: %w", err)
		}
		data, _ := os.ReadFile(path)
		owner := strings.TrimSpace(string(data))
		suffix := ""
		if owner != "" {
			suffix = " (pid " + owner + ")"
		}
		if !time.Now().Before(deadline) {
			return nil, fmt.Errorf("another Goddard daemon already owns %s%s", directory, suffix)
		}
		if !announced && logf != nil {
			if owner == "" {
				logf("waiting for Goddard daemon to release %s", directory)
			} else {
				logf("waiting for Goddard daemon pid %s to release %s", owner, directory)
			}
			announced = true
		}
		time.Sleep(retry)
	}
	if err = file.Truncate(0); err != nil {
		return nil, err
	}
	if _, err = file.Seek(0, 0); err != nil {
		return nil, err
	}
	if _, err = fmt.Fprint(file, os.Getpid()); err != nil {
		return nil, err
	}
	if err = file.Sync(); err != nil {
		return nil, err
	}
	success = true
	return file, nil
}
