package storage

import "golang.org/x/sys/unix"

func hostMemoryLevel() memoryLevel {
	usable, err := unix.SysctlUint32("kern.memorystatus_level")
	if err != nil {
		return normalMemory
	}
	return macMemoryLevel(int32(usable))
}
