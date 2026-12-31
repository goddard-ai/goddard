package backend

import (
	"encoding/base64"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type computerPreviewRevision struct {
	modified time.Time
	size     int64
}

type computerPreviewTarget struct {
	Window *uint64 `json:"windowId"`
	Bundle *string `json:"bundleId"`
	Team   *string `json:"teamId,omitempty"`
	App    *string `json:"appName"`
	Title  *string `json:"windowTitle"`
	Width  *uint32 `json:"width"`
	Height *uint32 `json:"height"`
}

// The helper overwrites each window file in place. Record only complete
// revisions so a partial write can be retried on the next poll.
func (a *computerApprovals) previews(dir string, entries []os.DirEntry, seen map[string]computerPreviewRevision, baseline bool) {
	for _, entry := range entries {
		name := entry.Name()
		if !strings.HasPrefix(name, "preview-") || !strings.HasSuffix(name, ".json") {
			continue
		}
		window, err := strconv.ParseUint(strings.TrimSuffix(strings.TrimPrefix(name, "preview-"), ".json"), 10, 64)
		if err != nil {
			continue
		}
		info, err := entry.Info()
		if err != nil || !info.Mode().IsRegular() || info.Size() <= 0 || info.Size() > 32<<20 {
			continue
		}
		revision := computerPreviewRevision{info.ModTime(), info.Size()}
		if seen[name] == revision {
			continue
		}
		if baseline {
			seen[name] = revision
			continue
		}
		payload := readComputerPreview(filepath.Join(dir, name), window, revision)
		if payload == nil {
			continue
		}
		seen[name] = revision
		a.hub.Emit(a.task, a.runtime, transport.DriverEvent{Kind: "computerUseUpdated", Payload: payload}, false)
	}
}

func readComputerPreview(path string, window uint64, revision computerPreviewRevision) json.RawMessage {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, revision.size+1))
	if err != nil || int64(len(data)) != revision.size {
		return nil
	}
	info, err := f.Stat()
	if err != nil || !info.ModTime().Equal(revision.modified) {
		return nil
	}
	var update struct {
		Target computerPreviewTarget `json:"target"`
		URL    string                `json:"imageUrl"`
	}
	if json.Unmarshal(data, &update) != nil {
		return nil
	}
	t := update.Target
	if t.Window == nil || *t.Window != window || t.Bundle == nil || t.App == nil || t.Title == nil || t.Width == nil || t.Height == nil {
		return nil
	}
	encoded, ok := strings.CutPrefix(update.URL, "data:image/png;base64,")
	if !ok {
		return nil
	}
	decoded, err := base64.StdEncoding.DecodeString(encoded)
	if err != nil || len(decoded) == 0 {
		return nil
	}
	payload, _ := json.Marshal(map[string]any{"target": t, "phase": "running", "visible": true, "imageUrl": update.URL})
	return payload
}
