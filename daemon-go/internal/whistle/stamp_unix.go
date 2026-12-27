//go:build darwin || linux

package whistle

import (
	"os"
	"syscall"
)

const nonblock = syscall.O_NONBLOCK
const cacheStatus = true

func sameStamp(a, b os.FileInfo) bool {
	return os.SameFile(a, b) && a.ModTime() == b.ModTime() && changeTime(a.Sys().(*syscall.Stat_t)) == changeTime(b.Sys().(*syscall.Stat_t))
}
