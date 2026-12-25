package storage

import (
	"os"
	"path/filepath"
	"runtime"
)

// ProductionDataDirectory resolves the release daemon's data directory using
// the same override and platform defaults as the Rust state store.
func ProductionDataDirectory() (string, error) {
	return filepath.Abs(productionDataDirectory(runtime.GOOS, os.Getenv, os.TempDir()))
}

func productionDataDirectory(platform string, getenv func(string) string, temp string) string {
	if override := getenv("GODDARD_DEV_DATA_DIR"); override != "" {
		return override
	}
	home := getenv("HOME")
	var parent string
	switch platform {
	case "darwin":
		if home != "" {
			parent = filepath.Join(home, "Library", "Application Support")
		}
	case "windows":
		parent = getenv("LOCALAPPDATA")
	default:
		parent = getenv("XDG_DATA_HOME")
		if !filepath.IsAbs(parent) {
			parent = ""
			if home != "" {
				parent = filepath.Join(home, ".local", "share")
			}
		}
	}
	if parent == "" {
		parent = temp
	}
	return filepath.Join(parent, "Goddard")
}
