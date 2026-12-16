//go:build darwin

package storage

import (
	"runtime"
	"syscall"
	"unsafe"
)

func excludeScratchFromBackup(path string) {
	p, err := syscall.BytePtrFromString(path)
	if err != nil {
		return
	}
	name, _ := syscall.BytePtrFromString("com.apple.metadata:com_apple_backup_excludeItem")
	value := []byte("com.apple.backupd")
	_, _, _ = syscall.Syscall6(syscall.SYS_SETXATTR, uintptr(unsafe.Pointer(p)), uintptr(unsafe.Pointer(name)), uintptr(unsafe.Pointer(&value[0])), uintptr(len(value)), 0, 0)
	runtime.KeepAlive(value)
}
