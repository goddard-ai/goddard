package storage

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"
)

// BlobStore uses the same sharded, content-addressed files as the Rust daemon.
type BlobStore struct{ root string }

func NewBlobStore(dataDir string) *BlobStore {
	return &BlobStore{root: filepath.Join(dataDir, "blobs")}
}

func blobExtension(mime string) string {
	switch mime {
	case "image/png":
		return "png"
	case "image/jpeg", "image/jpg":
		return "jpg"
	case "image/gif":
		return "gif"
	case "image/webp":
		return "webp"
	case "image/bmp":
		return "bmp"
	case "image/svg+xml":
		return "svg"
	case "image/tiff", "image/tif":
		return "tiff"
	case "image/ico":
		return "ico"
	case "image/x-portable-anymap":
		return "pnm"
	default:
		return "bin"
	}
}

func blobFingerprint(data []byte) uint64 {
	var hash uint64 = 0xcbf29ce484222325
	for _, b := range data {
		hash ^= uint64(b)
		hash *= 0x100000001b3
	}
	return hash ^ (uint64(len(data)) * 0x9e3779b97f4a7c15)
}

func (s *BlobStore) PathFor(reference string) (string, error) {
	name, ok := strings.CutPrefix(reference, "waku-blob:")
	if !ok || len(name) < 2 || strings.Contains(name, "/") || strings.Contains(name, "..") || !utf8.ValidString(name[:2]) || (filepath.Separator == '\\' && strings.Contains(name, `\`)) {
		return "", errors.New("invalid blob reference")
	}
	return filepath.Join(s.root, name[:2], name), nil
}

func (s *BlobStore) Store(mime string, data []byte) (reference, path string, err error) {
	name := fmt.Sprintf("%016x.%s", blobFingerprint(data), blobExtension(mime))
	reference = "waku-blob:" + name
	path, err = s.PathFor(reference)
	if err != nil {
		return "", "", err
	}
	if info, e := os.Stat(path); e == nil && info.Size() == int64(len(data)) {
		file, e := os.OpenFile(path, os.O_WRONLY, 0)
		if e == nil {
			e = file.Close()
			if e == nil {
				now := time.Now()
				e = os.Chtimes(path, now, now)
			}
			if e == nil {
				return reference, path, nil
			}
		}
	}
	if err = os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return "", "", err
	}
	var random [16]byte
	if _, err = rand.Read(random[:]); err != nil {
		return "", "", err
	}
	tmp := filepath.Join(filepath.Dir(path), name+"."+hex.EncodeToString(random[:])+".tmp")
	file, err := os.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0666)
	if err != nil {
		return "", "", err
	}
	defer os.Remove(tmp)
	_, err = file.Write(data)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return "", "", err
	}
	if err = os.Rename(tmp, path); err != nil {
		return "", "", err
	}
	return reference, path, nil
}

func (s *BlobStore) Read(reference string) ([]byte, error) {
	path, err := s.PathFor(reference)
	if err != nil {
		return nil, err
	}
	return os.ReadFile(path)
}

// storeDataURL keeps invalid, small or unwritable data inline, as Rust does.
func (s *BlobStore) storeDataURL(value string) string {
	if s == nil || strings.HasPrefix(value, "waku-blob:") {
		return value
	}
	header, encoded, ok := strings.Cut(value, ",")
	if !ok || !strings.HasPrefix(header, "data:") || !strings.Contains(header, ";base64") || strings.ContainsAny(encoded, "\r\n") {
		return value
	}
	mime, _, _ := strings.Cut(strings.TrimPrefix(header, "data:"), ";")
	data, err := base64.StdEncoding.Strict().DecodeString(encoded)
	if err != nil || len(data) < 8*1024 {
		return value
	}
	reference, _, err := s.Store(mime, data)
	if err != nil || len(reference) >= len(value) {
		return value
	}
	return reference
}
