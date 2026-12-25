package providers

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestChildSearchPathKeepsSearchPriorityAndAddsBinaryDirectory(t *testing.T) {
	root := t.TempDir()
	inherited := filepath.Join(root, "first")
	program := filepath.Join(root, "install", "provider")
	env := SearchEnvironment{InheritedPath: &inherited}
	path, ok := env.ChildSearchPath(program)
	if !ok {
		t.Fatal("valid search path was rejected")
	}
	parts := strings.Split(path, string(os.PathListSeparator))
	if parts[0] != inherited || parts[len(parts)-1] != filepath.Dir(program) {
		t.Fatalf("unexpected child search order: %v", parts)
	}
	bad := filepath.Join(root, "bad"+string(os.PathListSeparator)+"dir", "provider")
	if _, ok := env.ChildSearchPath(bad); ok {
		t.Fatal("unjoinable binary directory was accepted")
	}
}

func TestSearchPathsPrioritizeShellAndInheritedPath(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Unix search directories")
	}
	shell := "/shell:/shared"
	inherited := "/inherited:/shared"
	env := SearchEnvironment{ShellPath: &shell, InheritedPath: &inherited, Home: "/home/user"}
	want := []string{"/shell", "/shared", "/inherited", "/home/user/.local/bin", "/home/user/.bun/bin", "/home/user/.cargo/bin", "/home/user/.local/share/mise/shims", "/home/user/.volta/bin", "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"}
	got := env.SearchPaths()
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Fatalf("SearchPaths() = %#v, want %#v", got, want)
	}
}

func TestResolveOverride(t *testing.T) {
	root := t.TempDir()
	shellDir := filepath.Join(root, "shell")
	inheritedDir := filepath.Join(root, "inherited")
	for _, dir := range []string{shellDir, inheritedDir, filepath.Join(root, ".local", "bin")} {
		if err := os.MkdirAll(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	write := func(path string) {
		t.Helper()
		// Rust checks is_file, not whether the file has execute permission.
		if err := os.WriteFile(path, []byte("fixture"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	shellBinary := filepath.Join(shellDir, "provider")
	write(shellBinary)
	write(filepath.Join(inheritedDir, "provider"))
	localBinary := filepath.Join(root, ".local", "bin", "local-provider")
	write(localBinary)
	env := SearchEnvironment{ShellPath: &shellDir, InheritedPath: &inheritedDir, Home: root}
	for _, tc := range []struct {
		name, spec, want string
		ok               bool
	}{
		{"shell takes precedence", " provider ", shellBinary, true},
		{"home tool directory", "local-provider", localBinary, true},
		{"home expansion", "~/.local/bin/local-provider", localBinary, true},
		{"explicit path", shellBinary, shellBinary, true},
		{"directory is rejected", shellDir, "", false},
		{"missing path", filepath.Join(root, "absent"), "", false},
		{"empty", "   ", "", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, ok := env.ResolveOverride(tc.spec)
			if got != tc.want || ok != tc.ok {
				t.Errorf("ResolveOverride(%q) = %q, %v; want %q, %v", tc.spec, got, ok, tc.want, tc.ok)
			}
		})
	}
}

func TestEmptyPathEntrySearchesCurrentDirectory(t *testing.T) {
	// Use an absolute working directory through a subprocess-free temporary
	// filename in the existing working directory; avoid changing process cwd.
	file, err := os.CreateTemp(".", "provider-lookup-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.Remove(file.Name())
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
	path := ""
	env := SearchEnvironment{InheritedPath: &path}
	name := filepath.Base(file.Name())
	if got, ok := env.FindExecutable(name); !ok || got != name {
		t.Fatalf("FindExecutable(%q) = %q, %v", name, got, ok)
	}
}
