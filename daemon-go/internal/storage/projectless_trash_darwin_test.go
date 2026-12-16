//go:build darwin && cgo

package storage

import (
	"path/filepath"
	"testing"
)

func TestNativeTrashRejectsMissingWorkspace(t *testing.T) {
	if err := trashProjectlessWorkspace(filepath.Join(t.TempDir(), "does-not-exist")); err == nil {
		t.Fatal("Trash accepted a missing workspace")
	}
}
