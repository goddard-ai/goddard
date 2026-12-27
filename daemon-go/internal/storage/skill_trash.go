package storage

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
)

// TrashSkillInstall moves one install, preserving the target of a linked skill.
func TrashSkillInstall(dir string) error {
	name := filepath.Base(strings.TrimRight(dir, string(filepath.Separator)))
	if name == "" || name == "." || name == ".." || name == string(filepath.Separator) {
		return errors.New("invalid skill directory")
	}
	path, err := filepath.Abs(dir)
	if err != nil {
		return err
	}
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() && info.Mode()&os.ModeSymlink == 0 {
		return errors.New("invalid skill install")
	}
	return trashProjectlessWorkspace(path)
}
