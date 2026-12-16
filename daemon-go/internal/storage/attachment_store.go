package storage

import (
	"crypto/rand"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const maxAttachmentBytes = 32 * 1024 * 1024
const maxAttachmentFiles = 4096

// AttachmentStore maintains Rust-compatible archived and provider-writable
// snapshots under the daemon data directory.
type AttachmentStore struct{ root string }
type StoredAttachment struct {
	Reference string `json:"reference"`
	Path      string `json:"path"`
	Name      string `json:"name"`
	IsDir     bool   `json:"isDir"`
}
type AttachmentEntry struct {
	RelativePath string
	Data         []byte
}

func NewAttachmentStore(dataDir string) *AttachmentStore {
	return &AttachmentStore{root: filepath.Join(dataDir, "attachments")}
}

func attachmentRelative(path string) (string, error) {
	if path == "" || filepath.IsAbs(path) || filepath.VolumeName(path) != "" {
		return "", errors.New("attachment entry escapes its root")
	}
	parts := strings.Split(path, string(filepath.Separator))
	if len(parts) > 0 && parts[0] == "." {
		return "", errors.New("attachment entry escapes its root")
	}
	for _, part := range parts {
		if part == ".." {
			return "", errors.New("attachment entry escapes its root")
		}
	}
	clean := filepath.Clean(path)
	if clean == "." || clean == "" {
		return "", errors.New("attachment entry escapes its root")
	}
	return clean, nil
}
func attachmentName(name string) (string, error) {
	if !utf8.ValidString(name) {
		return "", errors.New("invalid attachment name")
	}
	clean, err := attachmentRelative(name)
	if err != nil || strings.ContainsRune(clean, filepath.Separator) {
		return "", errors.New("invalid attachment name")
	}
	return clean, nil
}
func attachmentID() (string, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", err
	}
	id[6] = (id[6] & 0x0f) | 0x40
	id[8] = (id[8] & 0x3f) | 0x80
	raw := hex.EncodeToString(id[:])
	return raw[:8] + "-" + raw[8:12] + "-" + raw[12:16] + "-" + raw[16:20] + "-" + raw[20:], nil
}

func (s *AttachmentStore) Import(name string, directory bool, entries []AttachmentEntry) (StoredAttachment, error) {
	if !directory && len(entries) != 1 {
		return StoredAttachment{}, errors.New("invalid attachment file")
	}
	if directory && len(entries) > maxAttachmentFiles {
		return StoredAttachment{}, errors.New("attachment directory contains too many files")
	}
	total := 0
	for i := range entries {
		if directory {
			clean, err := attachmentRelative(entries[i].RelativePath)
			if err != nil {
				return StoredAttachment{}, err
			}
			entries[i].RelativePath = clean
		}
		if len(entries[i].Data) > maxAttachmentBytes-total {
			return StoredAttachment{}, errors.New("attachment is larger than 32 MB")
		}
		total += len(entries[i].Data)
	}
	return s.materialize(name, func(target string) (bool, error) {
		if !directory {
			return false, os.WriteFile(target, entries[0].Data, 0666)
		}
		if err := os.MkdirAll(target, 0755); err != nil {
			return false, err
		}
		for _, entry := range entries {
			path := filepath.Join(target, entry.RelativePath)
			if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
				return false, err
			}
			if err := os.WriteFile(path, entry.Data, 0666); err != nil {
				return false, err
			}
		}
		return true, nil
	})
}

func (s *AttachmentStore) ImportPath(path string) (StoredAttachment, error) {
	if !filepath.IsAbs(path) {
		return StoredAttachment{}, errors.New("daemon attachment path must be absolute")
	}
	source, err := filepath.EvalSymlinks(path)
	if err != nil {
		return StoredAttachment{}, err
	}
	return s.materialize(filepath.Base(source), func(target string) (bool, error) { return copyAttachmentSource(source, target) })
}
func (s *AttachmentStore) materialize(name string, populate func(string) (bool, error)) (StoredAttachment, error) {
	name, err := attachmentName(name)
	if err != nil {
		return StoredAttachment{}, err
	}
	id, err := attachmentID()
	if err != nil {
		return StoredAttachment{}, err
	}
	staging := filepath.Join(s.root, "."+id+".tmp")
	destination := filepath.Join(s.root, id)
	if err = os.MkdirAll(s.root, 0755); err != nil {
		return StoredAttachment{}, err
	}
	if err = os.Mkdir(staging, 0755); err != nil {
		return StoredAttachment{}, err
	}
	defer func() { _ = setAttachmentWritable(staging); _ = os.RemoveAll(staging) }()
	archive, working := filepath.Join(staging, "archive"), filepath.Join(staging, "working")
	if err = os.Mkdir(archive, 0755); err != nil {
		return StoredAttachment{}, err
	}
	if err = os.Mkdir(working, 0755); err != nil {
		return StoredAttachment{}, err
	}
	isDir, err := populate(filepath.Join(archive, name))
	if err != nil {
		return StoredAttachment{}, err
	}
	if _, err = copyAttachmentSource(filepath.Join(archive, name), filepath.Join(working, name)); err != nil {
		return StoredAttachment{}, err
	}
	if err = setAttachmentPermissions(working, false); err != nil {
		return StoredAttachment{}, err
	}
	if err = setAttachmentPermissions(archive, true); err != nil {
		return StoredAttachment{}, err
	}
	if err = os.Rename(staging, destination); err != nil {
		return StoredAttachment{}, err
	}
	return StoredAttachment{Reference: "waku-attachment:v2:" + id, Path: filepath.Join(destination, "working", name), Name: name, IsDir: isDir}, nil
}

func copyAttachmentSource(source, target string) (bool, error) {
	info, err := os.Lstat(source)
	if err != nil {
		return false, err
	}
	if info.Mode()&os.ModeSymlink != 0 {
		return false, errors.New("symbolic-link attachments are not supported")
	}
	files, total := 0, int64(0)
	copyFile := func(src, dst string, info os.FileInfo) error {
		files++
		if files > maxAttachmentFiles {
			return errors.New("attachment directory contains too many files")
		}
		if info.Size() > int64(maxAttachmentBytes)-total {
			return errors.New("attachment is larger than 32 MB")
		}
		total += info.Size()
		in, e := os.Open(src)
		if e != nil {
			return e
		}
		defer in.Close()
		out, e := os.OpenFile(dst, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, info.Mode().Perm())
		if e != nil {
			return e
		}
		n, e := io.Copy(out, io.LimitReader(in, int64(maxAttachmentBytes)+1))
		if closeErr := out.Close(); e == nil {
			e = closeErr
		}
		if e != nil {
			return e
		}
		if n > info.Size() {
			if n-info.Size() > int64(maxAttachmentBytes)-total {
				return errors.New("attachment is larger than 32 MB")
			}
			total += n - info.Size()
		}
		return os.Chmod(dst, info.Mode().Perm())
	}
	if info.Mode().IsRegular() {
		if err = copyFile(source, target, info); err != nil {
			return false, err
		}
		return false, nil
	}
	if !info.IsDir() {
		return false, errors.New("attachment is not a file or directory")
	}
	if err = os.MkdirAll(target, 0755); err != nil {
		return false, err
	}
	err = filepath.WalkDir(source, func(path string, entry os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if path == source {
			return nil
		}
		if entry.Type()&os.ModeSymlink != 0 {
			return nil
		}
		rel, e := filepath.Rel(source, path)
		if e != nil {
			return e
		}
		dst := filepath.Join(target, rel)
		if entry.IsDir() {
			return os.MkdirAll(dst, 0755)
		}
		info, e := entry.Info()
		if e != nil {
			return e
		}
		if !info.Mode().IsRegular() {
			return nil
		}
		return copyFile(path, dst, info)
	})
	return true, err
}
func setAttachmentPermissions(root string, readonly bool) error {
	return filepath.WalkDir(root, func(path string, entry os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.Type()&os.ModeSymlink != 0 || entry.IsDir() {
			return nil
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		if !info.Mode().IsRegular() {
			return nil
		}
		mode := info.Mode().Perm()
		if readonly {
			mode &^= 0222
		} else {
			mode |= 0200
		}
		return os.Chmod(path, mode)
	})
}
func setAttachmentWritable(root string) error {
	if _, err := os.Lstat(root); err != nil {
		return err
	}
	return setAttachmentPermissions(root, false)
}

func (s *AttachmentStore) Read(reference, path string) ([]byte, error) {
	id, ok := strings.CutPrefix(reference, "waku-attachment:")
	if !ok {
		return nil, errors.New("invalid attachment reference")
	}
	snapshot := strings.HasPrefix(id, "v2:")
	id = strings.TrimPrefix(id, "v2:")
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return nil, errors.New("invalid attachment reference")
	}
	root := filepath.Join(s.root, id)
	providerRoot := root
	if snapshot {
		providerRoot = filepath.Join(root, "working")
	}
	for _, part := range strings.Split(path, string(filepath.Separator)) {
		if part == ".." {
			return nil, errors.New("attachment path does not belong to its reference")
		}
	}
	rel, err := filepath.Rel(providerRoot, path)
	if err != nil {
		return nil, errors.New("attachment path does not belong to its reference")
	}
	rel, err = attachmentRelative(rel)
	if err != nil {
		return nil, errors.New("attachment path does not belong to its reference")
	}
	if snapshot {
		return os.ReadFile(filepath.Join(root, "archive", rel))
	}
	return os.ReadFile(path)
}
