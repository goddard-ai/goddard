//go:build !linux

package storage

import "os"

func renameTrashDirectory(source, destination string) error { return os.Rename(source, destination) }

func isCrossDeviceTrashError(error) bool { return false }
