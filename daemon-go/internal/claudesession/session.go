// Package claudesession reads Claude Code's native session store.
package claudesession

import (
	"bufio"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func ConfigDir() (string, error) {
	if path := os.Getenv("CLAUDE_CONFIG_DIR"); path != "" {
		return path, nil
	}
	home, err := os.UserHomeDir()
	return filepath.Join(home, ".claude"), err
}

func Open(id string) (*os.File, error) {
	if _, err := wireuuid.Normalize(id); err != nil {
		return nil, errors.New("invalid Claude session ID")
	}
	root, err := ConfigDir()
	if err != nil {
		return nil, err
	}
	projects := filepath.Join(root, "projects")
	dirs, err := os.ReadDir(projects)
	if err != nil {
		return nil, err
	}
	for _, dir := range dirs {
		path := filepath.Join(projects, dir.Name(), id+".jsonl")
		if info, err := os.Stat(path); err == nil && info.Mode().IsRegular() && info.Size() > 0 {
			return os.Open(path)
		}
	}
	return nil, errors.New("Claude session not found")
}

// Transcript follows the append-only JSONL file, retaining only ancestry
// and titles. Claude can branch from an earlier message after a rewind.
type Transcript struct {
	info        os.FileInfo
	offset      int64
	title, leaf string
	nodes       map[string]node
}

type node struct {
	parent  string
	message bool
}

func (t *Transcript) Refresh(id string) (title, checkpoint string, err error) {
	f, err := Open(id)
	if err != nil {
		return "", "", err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return "", "", err
	}
	if t.info == nil || !os.SameFile(t.info, info) || info.Size() < t.offset {
		*t = Transcript{info: info, nodes: make(map[string]node)}
	}
	if _, err = f.Seek(t.offset, 0); err != nil {
		return "", "", err
	}
	scanner := bufio.NewScanner(f)
	scanner.Buffer(nil, 48<<20)
	// Count the original bytes including line endings. Retry a partial
	// final record on the next result if the CLI is still flushing.
	scanner.Split(func(data []byte, atEOF bool) (int, []byte, error) {
		advance, line, err := bufio.ScanLines(data, atEOF)
		if advance > 0 && data[advance-1] != '\n' && !json.Valid(line) {
			return 0, nil, nil
		}
		t.offset += int64(advance)
		return advance, line, err
	})
	for scanner.Scan() {
		var row struct {
			Type, UUID, ParentUUID, AITitle, CustomTitle string
			IsSidechain                                  bool
		}
		if json.Unmarshal(scanner.Bytes(), &row) != nil || row.IsSidechain {
			continue
		}
		switch row.Type {
		case "ai-title", "custom-title":
			title := row.AITitle
			if row.Type == "custom-title" {
				title = row.CustomTitle
			}
			if title = strings.TrimSpace(title); title != "" {
				t.title = title
			}
		case "user", "assistant", "system", "progress", "attachment":
			if row.UUID != "" {
				t.nodes[row.UUID] = node{row.ParentUUID, row.Type == "assistant" || row.Type == "user"}
				t.leaf = row.UUID
			}
		}
	}
	if err := scanner.Err(); err != nil {
		return "", "", err
	}
	id = t.leaf
	for steps := 0; id != ""; steps++ {
		if steps >= len(t.nodes) {
			return "", "", errors.New("invalid Claude transcript ancestry")
		}
		n, ok := t.nodes[id]
		if !ok {
			break
		}
		if n.message {
			return t.title, id, nil
		}
		id = n.parent
	}
	return t.title, "", nil
}
