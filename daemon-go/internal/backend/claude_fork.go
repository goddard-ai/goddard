package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/claudesession"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type claudeForkEntry struct {
	UUID, ParentUUID, LogicalParentUUID, Type, SessionID string
	IsSidechain                                          bool
	Replacements                                         []json.RawMessage
	raw                                                  map[string]any
}

func forkClaudeSession(ctx context.Context, id string, resume *string, count uint64, title string) (providerForkResult, error) {
	var result providerForkResult
	if resume == nil {
		h, err := loadClaudeSession(ctx, id)
		if err != nil {
			return result, err
		}
		if count == 0 || count > uint64(len(h.Turns)) {
			return result, errors.New("Claude checkpoint not found")
		}
		resume = h.Turns[count-1].ResumeAt
	}
	if resume == nil {
		return result, errors.New("missing Claude checkpoint")
	}
	if _, err := wireuuid.Normalize(*resume); err != nil {
		return result, errors.New("invalid Claude checkpoint")
	}
	file, err := claudesession.Open(id)
	if err != nil {
		return result, err
	}
	defer file.Close()
	// Fork the physical prefix, including alternate branches before the
	// checkpoint. Content replacements may be recorded after that prefix.
	var entries []claudeForkEntry
	var replacements []json.RawMessage
	found := false
	err = scanNativeLines(ctx, file, func(line []byte) {
		var entry claudeForkEntry
		if json.Unmarshal(line, &entry) != nil {
			return
		}
		if entry.Type == "content-replacement" && entry.SessionID == id {
			replacements = append(replacements, entry.Replacements...)
		}
		if found || entry.UUID == "" || entry.IsSidechain {
			return
		}
		switch entry.Type {
		case "user", "assistant", "system", "progress", "attachment":
		default:
			return
		}
		decoder := json.NewDecoder(bytes.NewReader(line))
		decoder.UseNumber()
		if decoder.Decode(&entry.raw) != nil {
			return
		}
		entries = append(entries, entry)
		found = entry.UUID == *resume
	})
	if err != nil {
		return result, err
	}
	if !found {
		return result, errors.New("Claude checkpoint missing from session")
	}
	ids := map[string]string{}
	byID := map[string]int{}
	last := -1
	for i, e := range entries {
		uid, err := runtimeUUID()
		if err != nil {
			return result, err
		}
		ids[e.UUID] = uid
		byID[e.UUID] = i
		if e.Type != "progress" {
			last = i
		}
	}
	if last < 0 {
		return result, errors.New("Claude fork has no messages")
	}
	forkID, err := runtimeUUID()
	if err != nil {
		return result, err
	}
	now := time.Now().UTC().Format("2006-01-02T15:04:05.000Z")
	path := filepath.Join(filepath.Dir(file.Name()), forkID+".jsonl")
	out, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return result, err
	}
	committed := false
	defer func() {
		if !committed {
			_ = out.Close()
			_ = os.Remove(path)
		}
	}()
	enc := json.NewEncoder(out)
	for i, e := range entries {
		if ctx.Err() != nil {
			return result, ctx.Err()
		}
		if e.Type == "progress" {
			continue
		}
		row := e.raw
		row["uuid"] = ids[e.UUID]
		row["sessionId"] = forkID
		row["parentUuid"] = nil
		parent := e.ParentUUID
		for hops := 0; parent != ""; hops++ {
			if hops >= len(entries) {
				return result, errors.New("cycle in Claude progress events")
			}
			idx, ok := byID[parent]
			if !ok {
				break
			}
			if entries[idx].Type != "progress" {
				row["parentUuid"] = ids[parent]
				break
			}
			parent = entries[idx].ParentUUID
		}
		row["logicalParentUuid"] = nil
		if logical, ok := ids[e.LogicalParentUUID]; ok {
			row["logicalParentUuid"] = logical
		}
		row["isSidechain"] = false
		row["forkedFrom"] = map[string]string{"sessionId": id, "messageUuid": e.UUID}
		if _, ok := row["timestamp"]; !ok || i == last {
			row["timestamp"] = now
		}
		for _, key := range []string{"teamName", "agentName", "slug", "sourceToolAssistantUUID"} {
			delete(row, key)
		}
		if err := enc.Encode(row); err != nil {
			return result, err
		}
	}
	metadata := func(kind, key string, value any) error {
		uid, err := runtimeUUID()
		if err != nil {
			return err
		}
		return enc.Encode(map[string]any{"type": kind, key: value, "sessionId": forkID, "uuid": uid, "timestamp": now})
	}
	if len(replacements) > 0 {
		if err := metadata("content-replacement", "replacements", replacements); err != nil {
			return result, err
		}
	}
	title = strings.TrimSpace(title)
	if title == "" {
		title = "Goddard rewind"
	}
	if err := metadata("custom-title", "customTitle", title); err != nil {
		return result, err
	}
	if err := out.Close(); err != nil {
		return result, err
	}
	committed = true
	cursor := claudeCursor(forkID)
	cursor["resumeAt"] = ids[*resume]
	return providerForkResult{Cursor: cursor, MessageIDs: ids, SourceResumeAt: *resume}, nil
}
