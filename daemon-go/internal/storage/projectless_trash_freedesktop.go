package storage

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"
)

// freedesktopTrash moves a workspace to the trash belonging to its mount.
// Mounts are supplied by the host so the format can be tested in isolation.
func freedesktopTrash(path, homeTrash string, mounts []string, uid int, now time.Time) error {
	// Resolve the parent only. A linked skill is itself the item to trash.
	parent, err := filepath.EvalSymlinks(filepath.Dir(path))
	if err != nil {
		return err
	}
	source, err := filepath.Abs(filepath.Join(parent, filepath.Base(path)))
	if err != nil {
		return err
	}
	info, err := os.Lstat(source)
	if err != nil {
		return err
	}
	if !info.IsDir() && info.Mode()&os.ModeSymlink == 0 {
		return errors.New("workspace is not a directory")
	}
	trash, err := canonicalizeExistingParents(homeTrash)
	if err != nil {
		return err
	}
	sourceMount := containingMount(source, mounts)
	homeMount := containingMount(trash, mounts)
	if sourceMount != homeMount {
		shared := filepath.Join(sourceMount, ".Trash")
		sharedInfo, sharedErr := os.Lstat(shared)
		perUser := filepath.Join(shared, strconv.Itoa(uid))
		if sharedErr == nil && sharedInfo.IsDir() && sharedInfo.Mode()&os.ModeSymlink == 0 && sharedInfo.Mode()&os.ModeSticky != 0 {
			if userInfo, e := os.Lstat(perUser); e == nil && userInfo.IsDir() && userInfo.Mode()&os.ModeSymlink == 0 {
				trash = perUser
			} else {
				trash = filepath.Join(sourceMount, ".Trash-"+strconv.Itoa(uid))
			}
		} else {
			trash = filepath.Join(sourceMount, ".Trash-"+strconv.Itoa(uid))
		}
		if err = os.Mkdir(trash, 0700); err != nil && !errors.Is(err, fs.ErrExist) {
			return err
		}
		trashInfo, err := os.Lstat(trash)
		if err != nil {
			return err
		}
		if !trashInfo.IsDir() || trashInfo.Mode()&os.ModeSymlink != 0 {
			return errors.New("mounted Trash is not a real directory")
		}
	}
	return moveToFreedesktopTrash(source, trash, now)
}
func containingMount(path string, mounts []string) string {
	best := string(filepath.Separator)
	for _, mount := range mounts {
		if _, ok := pathWithin(mount, path); ok && len(mount) > len(best) {
			best = mount
		}
	}
	return best
}
func canonicalizeExistingParents(path string) (string, error) {
	path, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	tail := []string{}
	for {
		resolved, err := filepath.EvalSymlinks(path)
		if err == nil {
			for i := len(tail) - 1; i >= 0; i-- {
				resolved = filepath.Join(resolved, tail[i])
			}
			return resolved, nil
		}
		if !errors.Is(err, fs.ErrNotExist) {
			return "", err
		}
		parent := filepath.Dir(path)
		if parent == path {
			return "", err
		}
		tail = append(tail, filepath.Base(path))
		path = parent
	}
}
func moveToFreedesktopTrash(source, trash string, now time.Time) error {
	files, infoDir := filepath.Join(trash, "files"), filepath.Join(trash, "info")
	if err := os.MkdirAll(files, 0700); err != nil {
		return err
	}
	if err := os.MkdirAll(infoDir, 0700); err != nil {
		return err
	}
	sourceInfo, err := os.Lstat(source)
	if err != nil {
		return err
	}
	name := filepath.Base(source)
	for n := 1; ; n++ {
		candidate := name
		if n > 1 {
			candidate = fmt.Sprintf("%s.%d", name, n)
		}
		infoPath := filepath.Join(infoDir, candidate+".trashinfo")
		info, err := os.OpenFile(infoPath, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
		if errors.Is(err, fs.ErrExist) {
			continue
		}
		if err != nil {
			return err
		}
		_, err = fmt.Fprintf(info, "[Trash Info]\nPath=%s\nDeletionDate=%s\n", encodeTrashPath(source), now.Local().Format("2006-01-02T15:04:05"))
		if e := info.Close(); err == nil {
			err = e
		}
		if err != nil {
			_ = os.Remove(infoPath)
			return err
		}
		destination := filepath.Join(files, candidate)
		if sourceInfo.Mode()&os.ModeSymlink != 0 {
			// Recreate the link without touching its target, even across mounts.
			target, readErr := os.Readlink(source)
			if readErr != nil {
				_ = os.Remove(infoPath)
				return readErr
			}
			if err = os.Symlink(target, destination); err != nil {
				_ = os.Remove(infoPath)
				if errors.Is(err, fs.ErrExist) {
					continue
				}
				return err
			}
			if current, e := os.Lstat(source); e != nil || !os.SameFile(sourceInfo, current) {
				return errors.New("skill link changed while moving to Trash")
			}
			return os.Remove(source)
		}
		if err = os.Mkdir(destination, 0700); err != nil {
			_ = os.Remove(infoPath)
			if errors.Is(err, fs.ErrExist) {
				continue
			}
			return err
		}
		if err = renameTrashDirectory(source, destination); err != nil {
			if !isCrossDeviceTrashError(err) {
				_ = os.Remove(destination)
				_ = os.Remove(infoPath)
				return err
			}
			if err = copyTrashWorkspace(source, destination); err != nil {
				if cleanupErr := os.RemoveAll(destination); cleanupErr == nil {
					_ = os.Remove(infoPath)
				}
				return err
			}
			// Keep the completed copy and metadata if removing the original
			// fails: the partially removed workspace is still recoverable.
			if err = os.RemoveAll(source); err != nil {
				return fmt.Errorf("workspace was copied to Trash but its original could not be removed: %w", err)
			}
		}
		return nil
	}
}
func encodeTrashPath(path string) string {
	const hex = "0123456789ABCDEF"
	var b strings.Builder
	for _, v := range []byte(filepath.ToSlash(path)) {
		if v == '/' || v >= 'a' && v <= 'z' || v >= 'A' && v <= 'Z' || v >= '0' && v <= '9' || v == '-' || v == '_' || v == '.' || v == '~' {
			b.WriteByte(v)
		} else {
			b.WriteByte('%')
			b.WriteByte(hex[v>>4])
			b.WriteByte(hex[v&15])
		}
	}
	return b.String()
}

// parseLinuxMountInfo reads mount points rather than device IDs, because bind
// mounts on the same device may have distinct Trash locations.
func parseLinuxMountInfo(data string) []string {
	result := []string{}
	for _, line := range strings.Split(data, "\n") {
		fields := strings.Fields(line)
		if len(fields) < 6 {
			continue
		}
		mount, err := decodeMountPath(fields[4])
		if err == nil && filepath.IsAbs(mount) {
			result = append(result, filepath.Clean(mount))
		}
	}
	sort.Slice(result, func(i, j int) bool { return len(result[i]) > len(result[j]) })
	return result
}
func decodeMountPath(value string) (string, error) {
	var b strings.Builder
	for i := 0; i < len(value); i++ {
		if value[i] != '\\' {
			b.WriteByte(value[i])
			continue
		}
		if i+3 >= len(value) {
			return "", errors.New("invalid mount escape")
		}
		v, err := strconv.ParseUint(value[i+1:i+4], 8, 8)
		if err != nil {
			return "", err
		}
		b.WriteByte(byte(v))
		i += 3
	}
	return b.String(), nil
}
