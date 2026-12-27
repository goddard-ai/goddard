package friends

import (
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
)

// TransferLinksDirectory follows dirs::document_dir on macOS and the
// configured XDG documents directory on Linux. Never evaluate shell input.
func TransferLinksDirectory(home string) string {
	docs := filepath.Join(home, "Documents")
	if runtime.GOOS == "linux" {
		cfg := os.Getenv("XDG_CONFIG_HOME")
		if !filepath.IsAbs(cfg) {
			cfg = filepath.Join(home, ".config")
		}
		raw, err := os.ReadFile(filepath.Join(cfg, "user-dirs.dirs"))
		if err != nil {
			return ""
		}
		docs = ""
		for line := range strings.SplitSeq(string(raw), "\n") {
			value, ok := strings.CutPrefix(strings.TrimSpace(line), "XDG_DOCUMENTS_DIR=")
			if !ok {
				continue
			}
			value, err = strconv.Unquote(value)
			if err != nil {
				return ""
			}
			if rel, ok := strings.CutPrefix(value, "$HOME/"); ok {
				value = filepath.Join(home, rel)
			}
			if filepath.IsAbs(value) && filepath.Clean(value) != home {
				docs = value
			}
		}
	}
	if docs == "" {
		return ""
	}
	return filepath.Join(docs, "Goddard", "From Friends")
}

// Only replace links to this exact transfer. Keep unrelated links and
// ordinary files even when two senders choose the same title.
func syncTransferLink(base, peer string, t transfer) {
	if base == "" || t.DestDir == "" || t.FileName == "" || t.Direction != "incoming" || t.Status != "done" {
		return
	}
	if os.MkdirAll(base, 0700) != nil {
		return
	}
	dest := filepath.Join(t.DestDir, t.FileName)
	if _, err := os.Lstat(dest); err != nil {
		dest = t.DestDir
	}
	ours := func(target string) bool { return target == dest || target == t.DestDir }
	name := linkComponent(peer, "friend") + "-" + linkComponent(t.Title, "files")
	occupied := func(file string) bool {
		path := filepath.Join(base, file)
		target, err := os.Readlink(path)
		if err == nil {
			return !ours(target)
		}
		_, err = os.Lstat(path)
		return !os.IsNotExist(err)
	}
	if occupied(name) {
		if len(t.ID) < 4 {
			return
		}
		name += "-" + t.ID[:4]
		if occupied(name) {
			return
		}
	}
	link := filepath.Join(base, name)
	target, err := os.Readlink(link)
	if err != nil || target != dest {
		if err == nil && ours(target) {
			if os.Remove(link) != nil {
				return
			}
		}
		if os.Symlink(dest, link) != nil {
			return
		}
	}
	entries, _ := os.ReadDir(base)
	for _, entry := range entries {
		if entry.Name() == name || entry.Type()&os.ModeSymlink == 0 {
			continue
		}
		path := filepath.Join(base, entry.Name())
		if target, err := os.Readlink(path); err == nil && ours(target) {
			_ = os.Remove(path)
		}
	}
}
