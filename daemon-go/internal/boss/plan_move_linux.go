package boss

import "golang.org/x/sys/unix"

func moveMissingPlan(src, dst int, name string) error {
	return unix.Renameat2(src, name, dst, name, unix.RENAME_NOREPLACE)
}
