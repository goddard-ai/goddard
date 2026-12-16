//go:build !darwin

package storage

func excludeScratchFromBackup(string) {}
