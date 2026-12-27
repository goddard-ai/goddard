//go:build !darwin && !linux

package whistle

import "os"

const nonblock = 0
const cacheStatus = false

func sameStamp(a, b os.FileInfo) bool { return os.SameFile(a, b) && a.ModTime() == b.ModTime() }
