package backend

import (
	"context"
	"database/sql"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// TaskAssets serves workspace files, scratch files, attachments, and blobs
// using the stores owned by this daemon's data directory.
func TaskAssets(db *sql.DB, live *storage.LiveSessions, root string, scratch *storage.ScratchStore, blobs *storage.BlobStore, fallback transport.RequestBackend, workspaceFiles *WorkspaceFileBackend) transport.RequestBackend {
	*workspaceFiles = WorkspaceFileBackend{DB: db, Sessions: live, Fallback: fallback}
	scratchFiles := &ScratchBackend{Store: scratch, Fallback: workspaceFiles}
	attachments := &AttachmentBackend{Store: storage.NewAttachmentStore(root), Fallback: scratchFiles}
	return &BlobBackend{Store: blobs, Sweep: func(ctx context.Context) {
		_ = storage.SweepAssets(ctx, db, root, time.Now())
	}, Fallback: attachments}
}
