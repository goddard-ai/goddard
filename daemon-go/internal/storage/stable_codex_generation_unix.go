//go:build unix

package storage

import "syscall"

// Avoid blocking the event pump if a FIFO replaces the file after Lstat.
const generationReadFlags = syscall.O_NONBLOCK | syscall.O_NOFOLLOW
