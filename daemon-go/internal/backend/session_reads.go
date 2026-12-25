package backend

import (
	"context"
	"database/sql"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// SessionReads assembles hydration, transcript payloads, windows, and search
// against the same live session index and persisted transcript store.
func SessionReads(db *sql.DB, live *storage.LiveSessions, bossCatalog func(context.Context) (BossCatalogView, error)) (transport.RequestBackend, *TranscriptWindowBackend) {
	projection := BossProjection(func(ctx context.Context, id string) (*EmployeeSelection, error) {
		view, err := bossCatalog(ctx)
		if err != nil {
			return nil, err
		}
		employee, ok := view.Employees[id]
		if !ok {
			return nil, nil
		}
		return &employee, nil
	})
	convert := func(ctx context.Context, id string) (bool, error) {
		return storage.ConvertTranscript(ctx, db, id)
	}
	hydration := &HydrationBackend{Sessions: live, Projection: projection}
	payloads := &TranscriptPayloadBackend{DB: db, Convert: convert, Fallback: hydration}
	windows := &TranscriptWindowBackend{DB: db, Flush: live.FlushSession, Convert: convert, Fallback: payloads}
	return &TranscriptFindBackend{DB: db, Flush: live.FlushSession, Convert: convert, Fallback: windows}, windows
}
