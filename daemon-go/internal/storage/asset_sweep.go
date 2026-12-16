package storage

import (
	"context"
	"database/sql"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const assetSweepGrace = time.Hour

// SweepAssets reclaims old assets absent from persisted sessions and drafts.
// Database errors fail closed: a partial reference set must never be used.
func SweepAssets(ctx context.Context, db *sql.DB, dataDir string, now time.Time) error {
	blobs, err := liveAssetReferences(ctx, db, "waku-blob:")
	if err != nil {
		return err
	}
	drafts, _ := os.ReadFile(filepath.Join(dataDir, "composer-drafts.json"))
	collectAssetReferences(string(drafts), "waku-blob:", blobs)
	cutoff := now.Add(-assetSweepGrace)
	_ = sweepBlobs(filepath.Join(dataDir, "blobs"), blobs, cutoff)
	attachments, err := liveAssetReferences(ctx, db, "waku-attachment:")
	if err != nil {
		return err
	}
	drafts, _ = os.ReadFile(filepath.Join(dataDir, "composer-drafts.json"))
	collectAssetReferences(string(drafts), "waku-attachment:", attachments)
	return sweepAttachments(filepath.Join(dataDir, "attachments"), attachments, cutoff)
}

func liveAssetReferences(ctx context.Context, db *sql.DB, scheme string) (map[string]struct{}, error) {
	rows, err := db.QueryContext(ctx, `SELECT data FROM session_details
        UNION ALL SELECT attachments FROM messages WHERE attachments != '[]'
        UNION ALL SELECT json_quote(CAST(p.content AS TEXT)) FROM transcript_payloads p
        JOIN session_details d ON d.session_id = p.session_id
        WHERE d.tool_text_fields > 0 AND p.field IN ('detail', 'arguments', 'output')
        AND instr(CAST(p.content AS TEXT), ?) > 0`, scheme)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	references := make(map[string]struct{})
	for rows.Next() {
		var data string
		if err = rows.Scan(&data); err != nil {
			return nil, err
		}
		collectAssetReferences(data, scheme, references)
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	return references, nil
}

func collectAssetReferences(data, scheme string, references map[string]struct{}) {
	for {
		start := strings.Index(data, scheme)
		if start < 0 {
			return
		}
		data = data[start:]
		end := strings.IndexByte(data, '"')
		if end < 0 {
			end = len(data)
		}
		references[data[:end]] = struct{}{}
		data = data[end:]
	}
}

func sweepBlobs(root string, live map[string]struct{}, cutoff time.Time) error {
	shards, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	for _, shard := range shards {
		if !shard.IsDir() {
			continue
		}
		dir := filepath.Join(root, shard.Name())
		entries, err := os.ReadDir(dir)
		if err != nil {
			return err
		}
		for _, entry := range entries {
			if _, ok := live["waku-blob:"+entry.Name()]; ok {
				continue
			}
			info, err := os.Stat(filepath.Join(dir, entry.Name()))
			if err != nil || !info.ModTime().Before(cutoff) {
				continue
			}
			_ = os.Remove(filepath.Join(dir, entry.Name()))
		}
	}
	return nil
}

func sweepAttachments(root string, live map[string]struct{}, cutoff time.Time) error {
	entries, err := os.ReadDir(root)
	if err != nil {
		return nil
	}
	for _, entry := range entries {
		id, err := wireuuid.Normalize(entry.Name())
		if err != nil {
			continue
		}
		if _, ok := live["waku-attachment:"+id]; ok {
			continue
		}
		if _, ok := live["waku-attachment:v2:"+id]; ok {
			continue
		}
		path := filepath.Join(root, entry.Name())
		info, err := os.Stat(path)
		if err != nil || !info.ModTime().Before(cutoff) {
			continue
		}
		if runtime.GOOS == "windows" {
			if err := setAttachmentWritable(path); err != nil {
				return err
			}
		}
		if err := os.RemoveAll(path); err != nil {
			return err
		}
	}
	return nil
}
