//go:build darwin || linux

package runtimeipc

import (
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"syscall"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ReadEndpoint accepts only current-user-owned, private namespace and endpoint
// files. The endpoint is opened without following a symlink and bounded to the
// same size as Rust's private runtime discovery record.
func ReadEndpoint(root string) (Endpoint, error) {
	var endpoint Endpoint
	info, err := os.Lstat(root)
	if err != nil {
		return endpoint, err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || !info.IsDir() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 {
		return endpoint, errors.New("invalid runtime namespace ownership")
	}
	fd, err := syscall.Open(filepath.Join(root, "endpoint.json"), syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0)
	if err != nil {
		return endpoint, err
	}
	f := os.NewFile(uintptr(fd), "runtime endpoint")
	defer f.Close()
	info, err = f.Stat()
	if err != nil {
		return endpoint, err
	}
	stat, ok = info.Sys().(*syscall.Stat_t)
	if !ok || !info.Mode().IsRegular() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 || info.Size() > 16*1024 {
		return endpoint, errors.New("invalid runtime endpoint ownership")
	}
	raw, err := io.ReadAll(io.LimitReader(f, 16*1024+1))
	if err != nil {
		return endpoint, err
	}
	if len(raw) > 16*1024 || json.Unmarshal(raw, &endpoint) != nil {
		return endpoint, errors.New("invalid runtime endpoint")
	}
	endpoint.Instance, err = wireuuid.Normalize(endpoint.Instance)
	if err != nil || endpoint.Namespace == "" || endpoint.Socket == "" {
		return Endpoint{}, errors.New("invalid runtime endpoint")
	}
	return endpoint, nil
}
