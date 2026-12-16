package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// HydrateStoredSession is an experimental storage-only hydration path. The
// caller supplies a canonical list skeleton and must coordinate live state
// separately; it does not implement Rust's in-memory hydration race handling,
// Boss projection, or the remaining legacy and malformed-data compatibility.
func HydrateStoredSession(ctx context.Context, conn *sql.Conn, skeleton map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	var id string
	if json.Unmarshal(skeleton["id"], &id) != nil {
		return nil, errors.New("invalid session ID")
	}
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	rows, err := LoadDetailRows(ctx, conn, id)
	if err != nil {
		return nil, err
	}
	if rows == nil {
		result := make(map[string]json.RawMessage, len(skeleton))
		for key, value := range skeleton {
			result[key] = append(json.RawMessage(nil), value...)
		}
		delete(result, "detail_loaded")
		return result, nil
	}
	restored, err := RestoreDetailText(rows)
	if err != nil {
		return nil, err
	}
	detail, err := decodeDetailFields(restored)
	if err != nil {
		return nil, err
	}
	return mergeSessionDetail(skeleton, detail, DecodeStoredMessages(rows.Messages))
}
