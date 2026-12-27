//go:build !darwin || !cgo

package backend

import "errors"

func computerBundleBusy(string) bool { return true }
func swapComputerBundle(string, string) error {
	return errors.New("Computer Use bundle replacement is unavailable")
}
