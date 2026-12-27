package storage

import (
	"archive/zip"
	"context"
	"errors"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"unicode/utf8"
)

type archiveReader struct {
	context.Context
	io.Reader
}

func (r archiveReader) Read(buf []byte) (int, error) {
	if err := r.Err(); err != nil {
		return 0, err
	}
	return r.Reader.Read(buf)
}

func (s *ProjectlessStore) ArchiveWorkspace(ctx context.Context, path string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	base, dest, err := s.workspaceLocation(path)
	if err != nil {
		return err
	}
	path = filepath.Clean(path)
	if err := rejectProjectlessSymlinks(base, path); err != nil {
		return err
	}
	if err := realDirectory(path); err != nil {
		return err
	}
	if err := ensureWorkspaceDirectory(filepath.Dir(s.root), filepath.Dir(dest)); err != nil {
		return err
	}
	if _, err := os.Lstat(dest); !errors.Is(err, os.ErrNotExist) {
		return errors.New("projectless workspace already has an archive")
	}
	file, err := os.CreateTemp(filepath.Dir(dest), ".workspace-*.partial")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	entries, err := captureWorkspace(ctx, path, file)
	err = errors.Join(err, file.Close())
	if err != nil {
		return err
	}
	// Read through EOF to check the CRC of every captured file before removing
	// the live directory. Refuse to retire a tree changed during capture.
	z, err := zip.OpenReader(file.Name())
	if err != nil {
		return err
	}
	for _, entry := range z.File {
		if err = copyZipEntry(ctx, entry, io.Discard); err != nil {
			break
		}
	}
	if err = errors.Join(err, z.Close()); err != nil {
		return err
	}
	if err := filepath.WalkDir(path, func(name string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if err := ctx.Err(); err != nil {
			return err
		}
		info, err := d.Info()
		if err != nil {
			return err
		}
		old, ok := entries[name]
		if !ok || !os.SameFile(info, old) || info.Size() != old.Size() || !info.ModTime().Equal(old.ModTime()) || info.Mode() != old.Mode() {
			return errors.New("workspace changed during archive")
		}
		delete(entries, name)
		return nil
	}); err != nil {
		return err
	}
	if len(entries) != 0 {
		return errors.New("workspace changed during archive")
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	if err := os.Rename(file.Name(), dest); err != nil {
		return err
	}
	return os.RemoveAll(path)
}

func captureWorkspace(ctx context.Context, path string, file *os.File) (map[string]fs.FileInfo, error) {
	root, err := os.OpenRoot(path)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	writer := zip.NewWriter(file)
	entries := map[string]fs.FileInfo{}
	err = filepath.WalkDir(path, func(name string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if err := ctx.Err(); err != nil {
			return err
		}
		info, err := d.Info()
		if err != nil {
			return err
		}
		entries[name] = info
		if name == path {
			return nil
		}
		rel, err := filepath.Rel(path, name)
		if err != nil {
			return err
		}
		header, err := zip.FileInfoHeader(info)
		if err != nil {
			return err
		}
		header.Name = filepath.ToSlash(rel)
		if !utf8.ValidString(header.Name) {
			return errors.New("workspace contains a filename that cannot be restored")
		}
		if info.IsDir() {
			header.Name += "/"
		} else if info.Mode().IsRegular() {
			header.Method = zip.Deflate
		}
		out, err := writer.CreateHeader(header)
		if err != nil {
			return err
		}
		switch {
		case info.IsDir():
			return nil
		case info.Mode()&os.ModeSymlink != 0:
			target, err := os.Readlink(name)
			if err != nil {
				return err
			}
			if !utf8.ValidString(target) {
				return errors.New("workspace contains a link that cannot be restored")
			}
			_, err = io.WriteString(out, target)
			return err
		case info.Mode().IsRegular():
			src, err := root.Open(rel)
			if err != nil {
				return err
			}
			_, err = io.Copy(out, archiveReader{ctx, src})
			return errors.Join(err, src.Close())
		default:
			return errors.New("workspace contains a special file that cannot be archived")
		}
	})
	return entries, errors.Join(err, writer.Close(), file.Sync())
}

func copyZipEntry(ctx context.Context, entry *zip.File, out io.Writer) error {
	r, err := entry.Open()
	if err != nil {
		return err
	}
	_, err = io.Copy(out, archiveReader{ctx, r})
	return errors.Join(err, r.Close())
}

func (s *ProjectlessStore) RestoreWorkspace(ctx context.Context, path string) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	base, archive, err := s.workspaceLocation(path)
	if err != nil {
		return false, err
	}
	path = filepath.Clean(path)
	if err := rejectProjectlessSymlinks(base, path); err == nil {
		return false, realDirectory(path)
	} else if !errors.Is(err, os.ErrNotExist) {
		return false, err
	}
	if err := ctx.Err(); err != nil {
		return false, err
	}
	if err := ensureWorkspaceDirectory(base, filepath.Dir(path)); err != nil {
		return false, err
	}
	if err := rejectProjectlessSymlinks(filepath.Dir(s.root), archive); errors.Is(err, os.ErrNotExist) {
		if err := os.Mkdir(path, 0700); err != nil {
			return false, err
		}
		return true, nil
	} else if err != nil {
		return false, err
	}
	file, err := zip.OpenReader(archive)
	if err != nil {
		return false, err
	}
	stage, err := os.MkdirTemp(filepath.Dir(path), ".workspace-restore-*")
	if err != nil {
		_ = file.Close()
		return false, err
	}
	defer os.RemoveAll(stage)
	if err := errors.Join(extractWorkspace(ctx, file.File, stage), file.Close()); err != nil {
		return false, err
	}
	if err := ctx.Err(); err != nil {
		return false, err
	}
	if _, err := os.Lstat(path); !errors.Is(err, os.ErrNotExist) {
		return false, errors.New("workspace appeared during restore")
	}
	if err := os.Rename(stage, path); err != nil {
		return false, err
	}
	return true, os.Remove(archive)
}

func extractWorkspace(ctx context.Context, files []*zip.File, stage string) error {
	// Defer all links until regular files are in place. Extraction can never
	// follow a link supplied by the archive into another workspace.
	links := map[string]string{}
	for _, f := range files {
		if err := ctx.Err(); err != nil {
			return err
		}
		name := filepath.FromSlash(f.Name)
		if !filepath.IsLocal(name) || containsParentComponent(name) || filepath.Clean(name) == "." {
			return errors.New("invalid projectless archive path")
		}
		target := filepath.Join(stage, name)
		if f.FileInfo().IsDir() {
			if err := os.MkdirAll(target, 0700); err != nil {
				return err
			}
			continue
		}
		if err := os.MkdirAll(filepath.Dir(target), 0700); err != nil {
			return err
		}
		if f.Mode()&os.ModeSymlink != 0 && runtime.GOOS != "windows" {
			if f.UncompressedSize64 > 65536 {
				return errors.New("invalid archived link")
			}
			var link strings.Builder
			if err := copyZipEntry(ctx, f, &link); err != nil {
				return err
			}
			if !utf8.ValidString(link.String()) {
				return errors.New("invalid archived link")
			}
			links[target] = link.String()
			continue
		}
		out, err := os.OpenFile(target, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600|f.Mode().Perm()&0100)
		if err != nil {
			return err
		}
		if err := errors.Join(copyZipEntry(ctx, f, out), out.Close()); err != nil {
			return err
		}
	}
	for path, link := range links {
		if err := os.Symlink(link, path); err != nil {
			return err
		}
	}
	return nil
}
