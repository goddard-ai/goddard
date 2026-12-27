package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ReplacementIdle is called with request and automation admission fenced.
// Detached landings can outlive the originating request, so check their
// queue as well as live routes and persisted work.
func (b *StableRuntimeBackend) ReplacementIdle(ctx context.Context, db *sql.DB, automations *AutomationReads, terminals func() int) bool {
	if b.Scratch.Sweeping() || b.RuntimeCount() != 0 || terminals() != 0 {
		return false
	}
	if b.CheckpointWorkspace != nil {
		if q := b.CheckpointWorkspace.landingQueue; q != nil {
			q.mu.Lock()
			busy := len(q.active) != 0 || len(q.pending) != 0
			q.mu.Unlock()
			if busy {
				return false
			}
		}
	}
	doc, err := automations.Read()
	if err != nil {
		return false
	}
	for _, raw := range doc.Runs {
		var run storage.StoredAutomationRun
		if json.Unmarshal(raw, &run) != nil || !run.Terminal() {
			return false
		}
	}
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	var busy bool
	err = db.QueryRowContext(ctx, `SELECT EXISTS(
SELECT 1 FROM sessions s LEFT JOIN session_details d ON d.session_id=s.id
WHERE s.status NOT IN ('idle','failed') OR d.data IS NULL
OR json_array_length(d.data,'$.queued_messages')>0
OR json_extract(d.data,'$.turns[#-1].status')='running')
OR EXISTS(SELECT 1 FROM boss_records WHERE collection='employees'
AND json_extract(data,'$.state') IN ('dispatching','working','finishing'))`).Scan(&busy)
	return err == nil && !busy
}
