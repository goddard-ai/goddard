//go:build darwin && !cgo

package resourcebroker

// Without libproc, a live leader cannot be verified and must not be signalled.
func processStartTime(uint32) (uint64, bool) { return 0, false }
