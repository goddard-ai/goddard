package repomap

import (
	"bufio"
	"context"
	"crypto/sha256"
	"errors"
	"io"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"strings"
	"unicode/utf8"

	ts "github.com/tree-sitter/go-tree-sitter"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type Index struct {
	files    map[string]file
	hashes   map[string][32]byte
	incoming map[string]int
}

// Scan returns an immutable snapshot. Reuse unchanged declarations while
// rebuilding edges against the complete new file set.
func Scan(ctx context.Context, dir string, previous *Index) (*Index, error) {
	root, err := os.OpenRoot(dir)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	paths, err := sources(ctx, dir)
	if err != nil {
		return nil, err
	}
	next := &Index{map[string]file{}, map[string][32]byte{}, map[string]int{}}
	parser := ts.NewParser()
	defer parser.Close()
	for _, name := range paths {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		data, err := readSource(root, name)
		if err != nil {
			continue
		}
		sum := sha256.Sum256(data)
		next.hashes[name] = sum
		if previous != nil && previous.hashes[name] == sum {
			next.files[name] = previous.files[name]
			continue
		}
		f, err := parse(parser, languages[path.Ext(name)], data)
		if err != nil {
			return nil, err
		}
		next.files[name] = f
	}
	next.edges()
	return next, nil
}

func readSource(root *os.Root, name string) ([]byte, error) {
	const maxBytes = 512 * 1024
	info, err := root.Lstat(name)
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxBytes {
		return nil, os.ErrInvalid
	}
	f, err := root.Open(name)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, maxBytes+1))
	if len(data) > maxBytes {
		return nil, os.ErrInvalid
	}
	return data, err
}

// Use Git's ignore engine even outside a repository. An empty temporary
// index includes tracked sources while respecting ignore rules for them too.
func sources(ctx context.Context, dir string) ([]string, error) {
	tmp, err := os.MkdirTemp("", "goddard-map-*")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(tmp)
	git := func(args ...string) *exec.Cmd {
		c := exec.CommandContext(ctx, "git", args...)
		c.Dir = dir
		for _, item := range os.Environ() {
			if !strings.HasPrefix(item, "GIT_") {
				c.Env = append(c.Env, item)
			}
		}
		c.Env = append(c.Env, "GIT_INDEX_FILE="+filepath.Join(tmp, "empty"), "GIT_OPTIONAL_LOCKS=0")
		return c
	}
	args := []string{"ls-files", "-z", "--others"}
	if err := subprocess.Run(ctx, git("rev-parse", "--show-toplevel"), "git:rev-parse"); err != nil {
		if err := subprocess.Run(ctx, git("init", "--quiet", "--bare", "--template=", tmp), "git:init"); err != nil {
			return nil, err
		}
		args = append([]string{"--git-dir=" + tmp, "--work-tree=" + dir}, args...)
	}
	// Git supports only one per-directory exclusion file per invocation.
	// Intersect both listings so .ignore cannot expose a .gitignore entry.
	names, err := listSources(ctx, git(append(args, "--exclude-standard", "--", ".")...), nil)
	if err != nil || len(names) == 0 {
		return nil, err
	}
	allowed := make(map[string]bool, len(names))
	for _, n := range names {
		allowed[n] = true
	}
	return listSources(ctx, git(append(args, "--exclude-per-directory=.ignore", "--", ".")...), allowed)
}
func listSources(ctx context.Context, cmd *exec.Cmd, allowed map[string]bool) ([]string, error) {
	release, err := subprocess.Acquire(ctx, "git:ls-files")
	if err != nil {
		return nil, err
	}
	defer release()
	out, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err = cmd.Start(); err != nil {
		return nil, err
	}
	reader := bufio.NewReader(out)
	var names []string
	for len(names) < 5000 {
		name, err := reader.ReadString(0)
		if err != nil {
			wait := cmd.Wait()
			if !errors.Is(err, io.EOF) {
				return nil, err
			}
			return names, wait
		}
		name = strings.TrimSuffix(name, "\x00")
		if allowed != nil && !allowed[name] {
			continue
		}
		if !utf8.ValidString(name) || !filepath.IsLocal(name) || strings.HasPrefix(name, ".") || strings.Contains(name, "/.") || languages[path.Ext(name)] == nil {
			continue
		}
		names = append(names, name)
	}
	_ = cmd.Process.Kill()
	_ = cmd.Wait()
	return names, nil
}

func bases(dir, s string) []string {
	switch {
	case strings.HasPrefix(s, "crate::"), strings.HasPrefix(s, "self::"), strings.HasPrefix(s, "super::"):
		prefix, rest, _ := strings.Cut(s, "::")
		if prefix == "crate" {
			dir = "src"
		} else if prefix == "super" {
			dir = path.Dir(dir)
		}
		var out []string
		parts := strings.Split(rest, "::")
		for n := len(parts); n > 0; n-- {
			out = append(out, path.Join(dir, strings.Join(parts[:n], "/")))
		}
		return out
	case strings.HasPrefix(s, "."):
		for i := 1; i < len(s) && s[i] == '.'; i++ {
			dir = path.Dir(dir)
		}
		return []string{path.Join(dir, strings.ReplaceAll(strings.TrimLeft(s, "./"), ".", "/"))}
	case strings.Contains(s, "::") || s == "":
		return nil
	case strings.Contains(s, "/"):
		return []string{s}
	case strings.Contains(s, "."):
		return []string{strings.ReplaceAll(s, ".", "/")}
	default:
		return []string{path.Join(dir, s), s}
	}
}

func (i *Index) resolve(name, s string) string {
	for _, base := range bases(path.Dir(name), s) {
		if _, ok := i.files[base]; ok && base != name {
			return base
		}
		stem := strings.TrimSuffix(base, path.Ext(base))
		for _, ext := range []string{".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".py", ".rs", ".go", ".swift"} {
			if target := stem + ext; target != name {
				if _, ok := i.files[target]; ok {
					return target
				}
			}
		}
		for _, entry := range []string{"index.ts", "index.tsx", "index.js", "mod.rs", "__init__.py"} {
			target := path.Join(base, entry)
			if _, ok := i.files[target]; ok && target != name {
				return target
			}
		}
	}
	return ""
}

func (i *Index) edges() {
	dirs := map[string][]string{}
	for name := range i.files {
		if dir := path.Dir(name); dir != "." {
			key := path.Base(dir)
			dirs[key] = append(dirs[key], dir)
		}
	}
	for name, f := range i.files {
		targets := map[string]bool{}
		for _, s := range f.imports {
			if target := i.resolve(name, s); target != "" {
				targets[target] = true
			}
			if strings.Contains(s, "/") && !strings.HasPrefix(s, ".") {
				if matches := dirs[path.Base(s)]; len(matches) == 1 {
					for target := range i.files {
						if target != name && strings.HasPrefix(target, matches[0]+"/") {
							targets[target] = true
						}
					}
				}
			}
		}
		for target := range targets {
			i.incoming[target]++
		}
	}
}
