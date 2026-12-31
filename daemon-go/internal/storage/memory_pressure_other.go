//go:build !darwin && !linux

package storage

func hostMemoryLevel() memoryLevel { return normalMemory }
