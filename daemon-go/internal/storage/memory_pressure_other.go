//go:build !darwin && !linux

package storage

func hostMemoryCritical() bool { return false }
