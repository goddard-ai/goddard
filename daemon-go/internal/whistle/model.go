// Package whistle manages the pinned offline transcription model and engine.
package whistle

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"time"
)

const modelURL = "https://huggingface.co/Cactus-Compute/whistle/resolve/d3ea19e0fe4f99fa7dfb9afa63070b1c6eacaff1/whistle.cact"
const modelDigest = "b6e02f048568ac5d01a2042556c658061e699acbc0aa2a1439f52f3d461dffeb"
const modelSize = 16919407

var unavailable = errors.New("Whistle dictation is unavailable on this build target")

type Model struct {
	path     string
	download sync.Mutex
	mu       sync.Mutex
	stamp    os.FileInfo
	valid    bool
}

// Release bundles share the user's model across daemon data directories.
var releaseBuild string

func New(dataDir, home string) *Model {
	if releaseBuild == "1" {
		dataDir = filepath.Join(home, ".goddard")
	}
	return &Model{path: filepath.Join(dataDir, "whistle", "whistle.cact")}
}

func matches(data []byte) bool {
	if len(data) != modelSize {
		return false
	}
	digest := sha256.Sum256(data)
	return hex.EncodeToString(digest[:]) == modelDigest
}

func (m *Model) Status() (bool, bool) {
	_, valid := m.read(cacheStatus)
	return nativeAvailable, valid
}

func (m *Model) read(cached bool) ([]byte, bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	f, err := os.OpenFile(m.path, os.O_RDONLY|nonblock, 0)
	if err != nil {
		return nil, false
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() != modelSize {
		return nil, false
	}
	if cached && m.stamp != nil && sameStamp(info, m.stamp) {
		return nil, m.valid
	}
	data, err := io.ReadAll(io.LimitReader(f, modelSize+1))
	if err != nil {
		return nil, false
	}
	after, err := f.Stat()
	if err != nil || after.Size() != modelSize || !sameStamp(info, after) {
		return nil, false
	}
	m.stamp, m.valid = info, matches(data)
	return data, m.valid
}

func (m *Model) Download(ctx context.Context) error {
	if !nativeAvailable {
		return unavailable
	}
	m.download.Lock()
	defer m.download.Unlock()
	if _, valid := m.read(false); valid {
		return nil
	}
	client := http.Client{Timeout: 120 * time.Second, CheckRedirect: func(req *http.Request, via []*http.Request) error {
		if len(via) > 5 || req.URL.Scheme != "https" {
			return errors.New("invalid Whistle download redirect")
		}
		return nil
	}}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, modelURL, nil)
	if err != nil {
		return err
	}
	res, err := client.Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		return errors.New("Whistle model download failed")
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return errors.New("Whistle model download failed")
	}
	return m.install(res.Body)
}

func (m *Model) install(src io.Reader) error {
	data, err := io.ReadAll(io.LimitReader(src, modelSize+1))
	if err != nil || !matches(data) {
		return errors.New("Whistle model download failed SHA-256 verification")
	}
	dir := filepath.Dir(m.path)
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, ".whistle-*.part")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	_, err = tmp.Write(data)
	if err = errors.Join(err, tmp.Close()); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), m.path)
}
