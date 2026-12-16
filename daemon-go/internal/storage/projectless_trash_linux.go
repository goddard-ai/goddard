//go:build linux

package storage

import (
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"time"
)

func trashProjectlessWorkspace(path string) error {
	homeTrash := os.Getenv("XDG_DATA_HOME")
	if homeTrash == "" {
		home := os.Getenv("HOME")
		if home == "" {
			return errors.New("neither XDG_DATA_HOME nor HOME is set")
		}
		homeTrash = filepath.Join(home, ".local", "share")
	}
	mounts, err := os.ReadFile("/proc/self/mountinfo")
	if err != nil {
		return err
	}
	return freedesktopTrash(path, filepath.Join(homeTrash, "Trash"), parseLinuxMountInfo(string(mounts)), os.Getuid(), time.Now())
}

// os.Rename rejects an existing destination directory before invoking the
// kernel. rename(2) replaces the empty directory reserved for this item.
func renameTrashDirectory(source, destination string) error {
	for {
		err := syscall.Rename(source, destination)
		if err != syscall.EINTR {
			return err
		}
	}
}

func isCrossDeviceTrashError(err error) bool { return errors.Is(err, syscall.EXDEV) }
