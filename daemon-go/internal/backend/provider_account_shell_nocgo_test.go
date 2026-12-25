//go:build (darwin || linux) && !cgo

package backend

import "testing"

func TestDefaultProviderShellRequiresAccountLookup(t *testing.T) {
	if _, err := NewDefaultProviderShellOwner(); err == nil {
		t.Fatal("automatic shell selection did not fail closed without account lookup")
	}
}
