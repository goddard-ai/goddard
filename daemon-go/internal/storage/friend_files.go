package storage

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

type transferEntry struct {
	Name  string `json:"name"`
	IsDir bool   `json:"isDir"`
	Size  uint64 `json:"sizeBytes"`
}

func transferNotice(path, sender string, total uint64) (map[string]any, error) {
	info, err := os.Lstat(path)
	if err != nil {
		return nil, err
	}
	if !info.IsDir() && !info.Mode().IsRegular() {
		return nil, errors.New("invalid transfer payload")
	}
	notice := map[string]any{"type": "transferReceived", "peerName": sender, "title": filepath.Base(path), "path": path, "isDir": info.IsDir(), "isImage": false, "sizeBytes": total, "entryCount": 0}
	if !info.IsDir() {
		notice["sizeBytes"] = info.Size()
		switch strings.ToLower(filepath.Ext(path)) {
		case ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg", ".tif", ".tiff", ".ico", ".pnm", ".pbm", ".pgm", ".ppm":
			notice["isImage"] = true
		}
		return notice, nil
	}
	entries, err := os.ReadDir(path)
	if err != nil {
		return nil, err
	}
	list := make([]transferEntry, 0, len(entries))
	for _, entry := range entries {
		item := transferEntry{Name: entry.Name(), IsDir: entry.IsDir()}
		if meta, err := entry.Info(); err == nil {
			item.Size = uint64(meta.Size())
		}
		list = append(list, item)
	}
	sort.SliceStable(list, func(i, j int) bool {
		a, b := list[i], list[j]
		if a.IsDir != b.IsDir {
			return a.IsDir
		}
		return strings.ToLower(a.Name) < strings.ToLower(b.Name)
	})
	notice["entryCount"] = len(list)
	if len(list) > 0 {
		notice["entries"] = list[:min(len(list), 64)]
	}
	return notice, nil
}

func (s *LiveSessions) ReceiveFriendFile(ctx context.Context, dir, peer, sender, title, path string, note *string, total uint64) (string, error) {
	notice, err := transferNotice(path, sender, total)
	if err != nil {
		return "", err
	}
	texts := []string{}
	if note != nil && *note != "" {
		texts = append(texts, *note)
	}
	receipt := fmt.Sprintf("%s sent you \"%s\".\n\nFiles are in %s\n\nThe files have not been opened or executed — decide whether you trust them before asking me to work with them.", sender, filepath.Base(path), filepath.Dir(path))
	return s.receiveFriendDelivery(ctx, dir, peer, sender, title, append(texts, receipt), notice)
}
