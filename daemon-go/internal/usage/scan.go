package usage

import (
	"context"
	"encoding/json"
	"errors"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"time"
)

type fileCache struct {
	size, mtime int64
	provider    string
	records     []record
}

// Scanner serializes scans and retains parsed records for unchanged files only.
type Scanner struct {
	DataDir string
	mu      sync.Mutex
	cache   map[string]fileCache
}

func bounds(raw json.RawMessage, now time.Time) (time.Time, time.Time, error) {
	today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, now.Location())
	first := today.AddDate(0, 0, 1-today.Day())
	var name string
	if json.Unmarshal(raw, &name) == nil {
		switch name {
		case "thisMonth":
			return first, today, nil
		case "lastMonth":
			return first.AddDate(0, -1, 0), first.AddDate(0, 0, -1), nil
		}
	}
	var window map[string]*uint32
	if json.Unmarshal(raw, &window) == nil && len(window) == 1 {
		if n := window["trailingDays"]; n != nil {
			return today.AddDate(0, 0, 1-int(min(max(*n, 1), 36500))), today, nil
		}
		if n := window["months"]; n != nil {
			start := first.AddDate(0, 1-int(max(*n, 1)), 0)
			if start.Year() < -262143 {
				start = first
			}
			return start, today, nil
		}
	}
	return time.Time{}, time.Time{}, errors.New("invalid usage window")
}

func providerDir(env, folder, sub string) string {
	base := os.Getenv(env)
	if base == "" {
		home, err := os.UserHomeDir()
		if err != nil {
			return ""
		}
		base = filepath.Join(home, folder)
	}
	return filepath.Join(base, sub)
}

// Scan groups local transcript usage by provider, model, calendar date and project.
func (s *Scanner) Scan(ctx context.Context, window json.RawMessage, roots []string) (map[string]any, error) {
	start, end, err := bounds(window, time.Now())
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	prices, status := loadRates(ctx, filepath.Join(s.DataDir, "usage-model-rates.json"), &http.Client{Timeout: 10 * time.Second})
	began := time.Now()
	h := newHistory(start, end, roots, prices)
	cutoff := start.Add(-36 * time.Hour)
	next := map[string]fileCache{}
	scanned, skipped := 0, 0
	problems := []string{}
	for _, source := range []struct{ provider, label, root string }{
		{"claude", "Claude Code", providerDir("CLAUDE_CONFIG_DIR", ".claude", "projects")},
		{"codex", "Codex", providerDir("CODEX_HOME", ".codex", "sessions")},
	} {
		info, err := os.Stat(source.root)
		if err != nil || !info.IsDir() {
			continue
		}
		root, err := filepath.EvalSymlinks(source.root)
		if err != nil {
			continue
		}
		err = filepath.WalkDir(root, func(path string, d fs.DirEntry, walkErr error) error {
			if err := ctx.Err(); err != nil {
				return err
			}
			if walkErr != nil {
				if path == root {
					problems = append(problems, source.label+" transcripts at "+source.root+" could not be read.")
				}
				return nil
			}
			if !d.Type().IsRegular() || filepath.Ext(path) != ".jsonl" {
				return nil
			}
			stat, err := d.Info()
			if err != nil {
				return nil
			}
			if stat.ModTime().Before(cutoff) {
				skipped++
				return nil
			}
			scanned++
			entry := s.cache[path]
			if entry.provider != source.provider || entry.size != stat.Size() || entry.mtime != stat.ModTime().UnixMilli() {
				records, err := readTranscript(ctx, path, source.provider)
				if err != nil {
					return ctx.Err()
				}
				entry = fileCache{stat.Size(), stat.ModTime().UnixMilli(), source.provider, records}
			}
			next[path] = entry
			for _, r := range entry.records {
				h.add(r)
			}
			return nil
		})
		if err != nil {
			return nil, err
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	s.cache = next
	result := h.result()
	result["window"] = window
	result["pricing"] = status
	result["scannedFiles"] = scanned
	result["skippedFiles"] = skipped
	result["errors"] = problems
	elapsed := time.Since(began)
	result["scanDuration"] = object{"secs": elapsed / time.Second, "nanos": elapsed % time.Second}
	return result, nil
}
