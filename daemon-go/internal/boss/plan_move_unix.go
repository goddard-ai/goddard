//go:build darwin || linux

package boss

import (
	"errors"
	"os"

	"golang.org/x/sys/unix"
)

// MigratePlanDocuments runs under the startup roster lease. As in the Rust
// daemon, migration is best effort. Conflicts remain in memory/plans so a
// retry never overwrites either version.
func MigratePlanDocuments(root string) {
	memory, err := bossDirectory(root, "boss/files/memory", false)
	if err != nil {
		return
	}
	defer memory.Close()
	files, err := bossDirectory(root, "boss/files", false)
	if err != nil {
		return
	}
	defer files.Close()
	mergePlanEntry(int(memory.Fd()), int(files.Fd()), "plans", true)
}

func mergePlanEntry(src, dst int, name string, directoryOnly bool) {
	var info unix.Stat_t
	if unix.Fstatat(src, name, &info, unix.AT_SYMLINK_NOFOLLOW) != nil {
		return
	}
	kind := info.Mode & unix.S_IFMT
	if kind != unix.S_IFDIR && (kind != unix.S_IFREG || directoryOnly) {
		return
	}
	if err := moveMissingPlan(src, dst, name); !errors.Is(err, unix.EEXIST) || kind != unix.S_IFDIR {
		return
	}
	const flags = unix.O_RDONLY | unix.O_DIRECTORY | unix.O_NOFOLLOW | unix.O_CLOEXEC
	fd, err := unix.Openat(src, name, flags, 0)
	if err != nil {
		return
	}
	from := os.NewFile(uintptr(fd), name)
	defer from.Close()
	to, err := unix.Openat(dst, name, flags, 0)
	if err != nil {
		return
	}
	defer unix.Close(to)
	entries, err := from.Readdirnames(-1)
	if err != nil {
		return
	}
	for _, entry := range entries {
		mergePlanEntry(fd, to, entry, false)
	}
	_ = unix.Unlinkat(src, name, unix.AT_REMOVEDIR)
}
