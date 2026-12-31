package storage

import "golang.org/x/sys/unix"

func hostMemoryCritical() bool {
	usable, err := unix.SysctlUint32("kern.memorystatus_level")
	return err == nil && macMemoryCritical(int32(usable))
}
