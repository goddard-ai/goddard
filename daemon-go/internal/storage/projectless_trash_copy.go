package storage

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
)

type trashSourceEntry struct {
	path string
	info fs.FileInfo
}

// copyTrashWorkspace copies only regular files, directories and symlinks into
// an already-reserved Trash entry. It verifies that source identities and
// metadata did not change during the copy before allowing source removal.
func copyTrashWorkspace(source, destination string) error {
	entries := []trashSourceEntry{}
	var copyDir func(string, string) error
	copyDir = func(src, dst string) error {
		before, err := os.Lstat(src)
		if err != nil {
			return err
		}
		if !before.IsDir() {
			return errors.New("workspace directory changed while copying")
		}
		entries = append(entries, trashSourceEntry{path: src, info: before})
		children, err := os.ReadDir(src)
		if err != nil {
			return err
		}
		for _, child := range children {
			inPath, outPath := filepath.Join(src, child.Name()), filepath.Join(dst, child.Name())
			info, err := os.Lstat(inPath)
			if err != nil {
				return err
			}
			switch {
			case info.Mode()&os.ModeSymlink != 0:
				target, err := os.Readlink(inPath)
				if err != nil {
					return err
				}
				if err = os.Symlink(target, outPath); err != nil {
					return err
				}
				entries = append(entries, trashSourceEntry{path: inPath, info: info})
			case info.IsDir():
				if err = os.Mkdir(outPath, 0700); err != nil {
					return err
				}
				if err = copyDir(inPath, outPath); err != nil {
					return err
				}
			case info.Mode().IsRegular():
				in, err := os.Open(inPath)
				if err != nil {
					return err
				}
				actual, err := in.Stat()
				if err != nil {
					_ = in.Close()
					return err
				}
				if !os.SameFile(info, actual) || !actual.Mode().IsRegular() {
					_ = in.Close()
					return errors.New("workspace file changed while copying")
				}
				out, err := os.OpenFile(outPath, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
				if err != nil {
					_ = in.Close()
					return err
				}
				_, copyErr := io.Copy(out, in)
				closeOut := out.Close()
				closeIn := in.Close()
				if copyErr != nil {
					return copyErr
				}
				if closeOut != nil {
					return closeOut
				}
				if closeIn != nil {
					return closeIn
				}
				if err = os.Chmod(outPath, trashCopiedMode(info.Mode())); err != nil {
					return err
				}
				entries = append(entries, trashSourceEntry{path: inPath, info: info})
			default:
				return fmt.Errorf("workspace contains unsupported file type: %s", inPath)
			}
		}
		return os.Chmod(dst, trashCopiedMode(before.Mode()))
	}
	if err := copyDir(source, destination); err != nil {
		return err
	}
	for _, entry := range entries {
		current, err := os.Lstat(entry.path)
		if err != nil {
			return err
		}
		if !os.SameFile(entry.info, current) || entry.info.Mode() != current.Mode() || entry.info.Size() != current.Size() || !entry.info.ModTime().Equal(current.ModTime()) {
			return errors.New("workspace changed while copying to Trash")
		}
	}
	return nil
}

func trashCopiedMode(mode fs.FileMode) fs.FileMode {
	return mode.Perm() | mode&(os.ModeSetuid|os.ModeSetgid|os.ModeSticky)
}
