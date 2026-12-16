//go:build !darwin

package storage

func platformSecretKeychain() secretKeychain { return nil }
