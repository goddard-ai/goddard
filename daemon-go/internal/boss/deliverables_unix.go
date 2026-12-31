//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type deliverableRecord struct {
	ID         string  `json:"id"`
	Name       string  `json:"name"`
	Path       string  `json:"path"`
	SourcePath *string `json:"sourcePath,omitempty"`
	Directory  bool    `json:"directory"`
	CreatedAt  uint64  `json:"createdAt"`
	UpdatedAt  uint64  `json:"updatedAt"`
	PinnedAt   *uint64 `json:"pinnedAt"`
	DormantAt  *uint64 `json:"dormantAt"`
	ArchivedAt *uint64 `json:"archivedAt"`
	ViewedAt   *uint64 `json:"viewedAt"`
	PlanID     string  `json:"planId,omitempty"`
}

func deliverablePlan(root string, raw json.RawMessage, source string) string {
	var plans []struct{ ID, PlanFile string }
	if json.Unmarshal(raw, &plans) != nil {
		return ""
	}
	for _, plan := range plans {
		name, err := bossFilePath(plan.PlanFile, false)
		if err != nil {
			continue
		}
		path, err := filepath.EvalSymlinks(filepath.Join(root, "boss", "files", name))
		if err == nil && path == source {
			return plan.ID
		}
	}
	return ""
}

func (l *PromptAuthorityLease) authorizeDeliverable(ctx context.Context, conn *sql.Conn, state planFields, caller, source string, workspace func() (string, error)) error {
	if caller == "" {
		return nil
	}
	denied := errors.New("only the boss or a human can change personas and Boss files")
	if ctx.Value(employeeAssignmentKey{}) != nil {
		employee, err := lookupAssignmentEmployee(state, caller, false)
		if err != nil {
			return err
		}
		if err = verifyEmployeeGrant(ctx, employee); err != nil {
			return err
		}
	}
	if err := l.ensureBossAuthority(ctx, conn, caller, denied); !errors.Is(err, denied) || source == "" {
		return err
	}
	outside := errors.New("employees can publish deliverables only from inside their own workspace")
	if workspace == nil || ctx.Value(employeeAssignmentKey{}) == nil {
		return outside
	}
	dir, err := workspace()
	if err != nil {
		return err
	}
	root, err := filepath.EvalSymlinks(dir)
	if err != nil {
		return outside
	}
	rel, err := filepath.Rel(root, source)
	if err != nil || !filepath.IsLocal(rel) {
		return outside
	}
	return nil
}

// Serialize publication with other roster writers. Copy before taking a
// SQLite write transaction so a large directory cannot block transcript saves.
func (g *PromptAuthorityGate) Deliverable(ctx context.Context, db *sql.DB, caller string, op DeliverableOperation, workspace func() (string, error), fresh func() (json.RawMessage, error)) (any, error) {
	lease, err := g.observe(ctx)
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	expected := &revision
	if len(raw) == 0 {
		if caller != "" || fresh == nil {
			return nil, errors.New("Boss state is unavailable")
		}
		raw, err = fresh()
		if err != nil {
			return nil, err
		}
		expected = nil
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	publish := op.Kind == "publishDeliverable"
	var source string
	var info os.FileInfo
	if publish {
		if !filepath.IsAbs(op.Path) {
			return nil, errors.New("deliverable paths must be absolute")
		}
		info, err = os.Stat(op.Path)
		if err != nil {
			return nil, errors.New("deliverable path does not exist")
		}
		source, err = filepath.EvalSymlinks(op.Path)
		if err != nil {
			return nil, err
		}
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	if caller != "" {
		if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
			return nil, err
		}
		authErr := lease.authorizeDeliverable(ctx, conn, state, caller, source, workspace)
		_, rollbackErr := conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		if err = errors.Join(authErr, rollbackErr); err != nil {
			return nil, err
		}
	}
	entries, err := continuityArray(state, "deliverables")
	if err != nil {
		return nil, err
	}
	var row deliverableRecord
	index := -1
	for i, raw := range entries {
		var item deliverableRecord
		if err = json.Unmarshal(raw, &item); err != nil {
			return nil, err
		}
		key := item.Path
		if item.SourcePath != nil {
			key = *item.SourcePath
		}
		if publish && key == op.Path || !publish && item.ID == op.ID {
			row, index = item, i
			break
		}
	}
	now := uint64(time.Now().Unix())
	if index < 0 {
		if !publish {
			return nil, errors.New("unknown deliverable")
		}
		row.ID, err = wireuuid.New()
		if err != nil {
			return nil, err
		}
		row.CreatedAt = now
		entries = append(entries, nil)
		index = len(entries) - 1
	}
	if id, err := wireuuid.Normalize(row.ID); err != nil || id != row.ID {
		return nil, errors.New("invalid deliverable id")
	}
	root := g.owner.Root()
	store := filepath.Join(root, "boss", "deliverables")
	var stamp *uint64
	if op.Value {
		stamp = &now
	}
	if publish || op.Kind == "dismissDeliverable" {
		dir, err := bossDirectory(root, "boss/deliverables", true)
		if err != nil {
			return nil, err
		}
		dir.Close()
		if err = recoverDeliverable(store, row.ID, row.SourcePath != nil); err != nil {
			return nil, err
		}
	}
	switch op.Kind {
	case "publishDeliverable":
		row.Name = filepath.Base(op.Path)
		if op.Name != nil {
			row.Name = strings.TrimSpace(*op.Name)
			if row.Name == "" || utf8.RuneCountInString(row.Name) > 100 {
				return nil, errors.New("name must contain 1–100 characters")
			}
		}
		row.Path, row.Directory, row.SourcePath, row.UpdatedAt = op.Path, info.IsDir(), nil, now
		row.PlanID = deliverablePlan(root, state["planning"], source)
		if !op.Reference {
			original, err := os.Lstat(op.Path)
			if err != nil {
				return nil, err
			}
			if original.Mode()&os.ModeSymlink != 0 {
				return nil, errors.New("deliverables cannot contain symlinks: " + op.Path)
			}
			row.Path, err = stageDeliverable(ctx, store, row.ID, source)
			if err != nil {
				return nil, err
			}
			row.SourcePath = &op.Path
		}
	case "dismissDeliverable":
		entries = append(entries[:index], entries[index+1:]...)
	case "pinDeliverable":
		row.PinnedAt = stamp
	case "sweepDeliverable":
		row.DormantAt = stamp
		if !op.Value {
			row.UpdatedAt = now
		}
	case "archiveDeliverable":
		row.ArchivedAt = stamp
	case "markDeliverableViewed":
		row.ViewedAt = &now
	default:
		return nil, errors.New("unknown deliverable operation")
	}
	stage := filepath.Join(store, ".stage-"+row.ID)
	discardStage := publish && !op.Reference
	defer func() {
		if discardStage {
			_ = os.RemoveAll(stage)
		}
	}()
	if op.Kind != "dismissDeliverable" {
		entries[index], _ = json.Marshal(row)
	}
	state["deliverables"], err = json.Marshal(entries)
	if err != nil {
		return nil, err
	}
	if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
		return nil, err
	}
	updated, err := json.Marshal(state)
	if err != nil {
		return nil, err
	}
	err = queueAttemptTransaction(ctx, conn, func() error {
		_, err := lease.SaveSnapshotInTransaction(ctx, conn, expected, updated)
		return err
	})
	if err != nil {
		return nil, err
	}
	discardStage = false
	if op.Kind == "dismissDeliverable" || publish && op.Reference {
		_ = os.RemoveAll(filepath.Join(store, row.ID))
	}
	if !publish {
		return map[string]string{"type": "saved"}, nil
	}
	if !op.Reference {
		if err = os.Rename(stage, filepath.Join(store, ".publish-"+row.ID)); err != nil {
			return nil, err
		}
		if err = recoverDeliverable(store, row.ID, true); err != nil {
			return nil, err
		}
	}
	return map[string]any{"type": "deliverablePublished", "reference": "deliverable:" + row.ID, "deliverable": row}, nil
}
