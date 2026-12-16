//go:build (!darwin && !linux) || (darwin && !cgo)

package storage

import "errors"

func trashProjectlessWorkspace(string) error {
	return errors.New("workspace Trash is unavailable on this platform")
}
