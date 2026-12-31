package storage

import "os"

func hostMemoryCritical() bool {
	data, err := os.ReadFile("/proc/pressure/memory")
	return err == nil && linuxMemoryCritical(string(data))
}
