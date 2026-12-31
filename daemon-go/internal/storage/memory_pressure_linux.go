package storage

import "os"

func hostMemoryLevel() memoryLevel {
	data, err := os.ReadFile("/proc/pressure/memory")
	if err != nil {
		return normalMemory
	}
	return linuxMemoryLevel(string(data))
}
