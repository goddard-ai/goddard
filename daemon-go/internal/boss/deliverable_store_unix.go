//go:build darwin || linux

package boss

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
	"golang.org/x/sys/unix"
)

const (
	maxDeliverableEntries = 10000
	maxDeliverableBytes   = 256 << 20
)

type deliverableBudget struct {
	entries int
	bytes   int64
}

// Walk the source through open descriptors. A concurrent symlink swap must
// never redirect an employee copy outside the authorized checkout.
func (b *deliverableBudget) copy(ctx context.Context, parent *os.File, name, source, dest string) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	b.entries++
	if b.entries > maxDeliverableEntries {
		return errors.New("deliverable exceeds 10000 entries")
	}
	fd, err := unix.Openat(int(parent.Fd()), name, unix.O_NOFOLLOW|unix.O_CLOEXEC|unix.O_RDONLY|unix.O_NONBLOCK, 0)
	if errors.Is(err, unix.ELOOP) {
		return fmt.Errorf("deliverables cannot contain symlinks: %s", source)
	}
	if err != nil {
		return err
	}
	in := os.NewFile(uintptr(fd), source)
	defer in.Close()
	info, err := in.Stat()
	if err != nil {
		return err
	}
	if info.IsDir() {
		if err = os.Mkdir(dest, 0700); err != nil {
			return err
		}
		for {
			names, err := in.Readdirnames(64)
			if errors.Is(err, io.EOF) {
				return nil
			}
			if err != nil {
				return err
			}
			for _, child := range names {
				if err = b.copy(ctx, in, child, filepath.Join(source, child), filepath.Join(dest, child)); err != nil {
					return err
				}
			}
		}
	}
	if !info.Mode().IsRegular() {
		return errors.New("deliverable must contain only regular files and directories")
	}
	remaining := maxDeliverableBytes - b.bytes
	if info.Size() > remaining {
		return errors.New("deliverable exceeds 256 MiB")
	}
	out, err := os.OpenFile(dest, os.O_WRONLY|os.O_CREATE|os.O_EXCL, info.Mode().Perm())
	if err != nil {
		return err
	}
	n, copyErr := io.Copy(out, io.LimitReader(in, remaining+1))
	if err = errors.Join(copyErr, out.Close()); err != nil {
		return err
	}
	if n > remaining {
		return errors.New("deliverable exceeds 256 MiB")
	}
	b.bytes += n
	return nil
}

func stageDeliverable(ctx context.Context, store, id, source string) (string, error) {
	base := filepath.Base(source)
	if base == "/" || base == "." || base == ".." {
		return "", errors.New("deliverable path must name a file or folder")
	}
	canonicalStore, err := filepath.EvalSymlinks(store)
	if err != nil {
		return "", err
	}
	if canonicalStore == source || strings.HasPrefix(canonicalStore, source+"/") {
		return "", errors.New("deliverable cannot contain its own store")
	}
	var parent *os.File
	if filepath.Dir(source) == "/" {
		parent, err = os.Open("/")
	} else {
		parent, err = bossDirectory("/", strings.TrimPrefix(filepath.Dir(source), "/"), false)
	}
	if err != nil {
		return "", err
	}
	defer parent.Close()
	stage := filepath.Join(store, ".stage-"+id)
	if err = os.Mkdir(stage, 0700); err != nil {
		return "", err
	}
	var budget deliverableBudget
	if err = budget.copy(ctx, parent, base, source, filepath.Join(stage, base)); err != nil {
		_ = os.RemoveAll(stage)
		return "", err
	}
	return filepath.Join(store, id, base), nil
}

// Use the same stage, publication intent and backup names as Rust. A stage
// alone can complete a first publication, never replace an existing copy.
func recoverDeliverable(store, id string, committed bool) error {
	if normalized, err := wireuuid.Normalize(id); err != nil || normalized != id {
		return errors.New("invalid deliverable id")
	}
	target := filepath.Join(store, id)
	stage, publish, backup := filepath.Join(store, ".stage-"+id), filepath.Join(store, ".publish-"+id), filepath.Join(store, ".backup-"+id)
	exists := map[string]bool{}
	for _, path := range []string{target, stage, publish, backup} {
		info, err := os.Lstat(path)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return err
		}
		if !info.IsDir() {
			return errors.New("invalid deliverable store entry")
		}
		exists[path] = true
	}
	if exists[stage] {
		if committed && !exists[target] && !exists[publish] {
			if err := os.Rename(stage, publish); err != nil {
				return err
			}
			exists[publish] = true
		} else if err := os.RemoveAll(stage); err != nil {
			return err
		}
	}
	if exists[publish] {
		if exists[target] {
			if err := os.RemoveAll(backup); err != nil {
				return err
			}
			if err := os.Rename(target, backup); err != nil {
				return err
			}
		}
		if err := os.Rename(publish, target); err != nil {
			if exists[target] || exists[backup] {
				return errors.Join(err, os.Rename(backup, target))
			}
			return err
		}
	} else if !exists[target] && exists[backup] {
		return os.Rename(backup, target)
	}
	if exists[backup] || exists[publish] && exists[target] {
		return os.RemoveAll(backup)
	}
	return nil
}

func RecoverDeliverables(root string, raw json.RawMessage) error {
	if len(raw) == 0 {
		return nil
	}
	var state struct {
		Deliverables []struct {
			ID         string
			SourcePath *string
		}
	}
	if err := json.Unmarshal(raw, &state); err != nil {
		return err
	}
	if len(state.Deliverables) == 0 {
		return nil
	}
	dir, err := bossDirectory(root, "boss/deliverables", false)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer dir.Close()
	for _, row := range state.Deliverables {
		if row.SourcePath != nil {
			if err := recoverDeliverable(filepath.Join(root, "boss", "deliverables"), row.ID, true); err != nil {
				return err
			}
		}
	}
	return nil
}
