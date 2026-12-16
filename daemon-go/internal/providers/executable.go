// Package providers contains provider discovery primitives for the Go daemon.
package providers

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

// SearchEnvironment is a snapshot of the inputs used for executable lookup.
// ShellPath is the cached login-shell PATH, not a request to launch a shell.
// A nil path differs from an empty path, which contains the current directory.
type SearchEnvironment struct {
	ShellPath, InheritedPath *string
	Home, LocalAppData       string
	ProgramFiles, SystemRoot string
	PathExt                  string
}

// SearchPaths returns directories in the same priority order as the Rust daemon.
func (env SearchEnvironment) SearchPaths() []string {
	var paths []string
	for _, value := range []*string{env.ShellPath, env.InheritedPath} {
		if value != nil {
			paths = append(paths, strings.Split(*value, string(os.PathListSeparator))...)
		}
	}
	if env.Home != "" {
		if runtime.GOOS == "windows" {
			for _, dir := range []string{"AppData/Roaming/npm", ".bun/bin", ".cargo/bin", "scoop/shims", "AppData/Local/Microsoft/WindowsApps", ".local/bin"} {
				paths = append(paths, joinPreservingPath(env.Home, filepath.FromSlash(dir)))
			}
			if env.LocalAppData != "" {
				for _, dir := range []string{"Volta/bin", "pnpm", "Programs/nodejs"} {
					paths = append(paths, joinPreservingPath(env.LocalAppData, filepath.FromSlash(dir)))
				}
			}
		} else {
			for _, dir := range []string{".local/bin", ".bun/bin", ".cargo/bin", ".local/share/mise/shims", ".volta/bin"} {
				paths = append(paths, joinPreservingPath(env.Home, filepath.FromSlash(dir)))
			}
		}
	}
	if runtime.GOOS == "windows" {
		if env.ProgramFiles != "" {
			paths = append(paths, filepath.Join(env.ProgramFiles, "nodejs"))
		}
		if env.SystemRoot != "" {
			system32 := filepath.Join(env.SystemRoot, "System32")
			paths = append(paths, filepath.Join(system32, "WindowsPowerShell/v1.0"), system32)
		}
	} else {
		paths = append(paths, "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin")
	}
	seen := make(map[string]bool, len(paths))
	result := paths[:0]
	for _, path := range paths {
		if !seen[path] {
			seen[path] = true
			result = append(result, path)
		}
	}
	return result
}

// ResolveOverride resolves a trimmed user override. It intentionally checks
// for a regular file rather than execute permission, matching the Rust daemon.
func (env SearchEnvironment) ResolveOverride(spec string) (string, bool) {
	spec = strings.TrimSpace(spec)
	if spec == "" {
		return "", false
	}
	if strings.HasPrefix(spec, "~/") {
		if env.Home == "" {
			return "", false
		}
		path := spec[2:]
		if !filepath.IsAbs(path) {
			path = joinPreservingPath(env.Home, path)
		}
		if regularFile(path) {
			return path, true
		}
		return "", false
	}
	return env.FindExecutable(spec)
}

// FindExecutable resolves a command against the captured search environment.
func (env SearchEnvironment) FindExecutable(name string) (string, bool) {
	if filepath.IsAbs(name) || filepath.VolumeName(name) != "" || strings.ContainsAny(name, string(os.PathSeparator)) || (runtime.GOOS == "windows" && strings.Contains(name, "/")) {
		return env.resolveFile(name)
	}
	for _, dir := range env.SearchPaths() {
		if path, ok := env.resolveFile(joinPreservingPath(dir, name)); ok {
			return path, true
		}
	}
	return "", false
}

func (env SearchEnvironment) resolveFile(path string) (string, bool) {
	if runtime.GOOS == "windows" {
		extensions := env.PathExt
		if strings.TrimSpace(extensions) == "" {
			extensions = ".COM;.EXE;.BAT;.CMD"
		}
		for _, ext := range strings.Split(extensions, ";") {
			ext = strings.TrimSpace(ext)
			if strings.HasPrefix(ext, ".") && regularFile(path+ext) {
				return path + ext, true
			}
		}
	}
	if regularFile(path) {
		return path, true
	}
	return "", false
}

func regularFile(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

// PathBuf::push does not clean relative components from the returned path.
func joinPreservingPath(dir, name string) string {
	if dir == "" || strings.HasSuffix(dir, string(os.PathSeparator)) {
		return dir + name
	}
	return dir + string(os.PathSeparator) + name
}
