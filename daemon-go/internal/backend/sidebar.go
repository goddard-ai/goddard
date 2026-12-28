package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

const sidebarConflict = "This field changed elsewhere. Use daemon state, or explicitly retry to apply your change."
const sidebarTaskConflict = "This task changed elsewhere. Refresh before applying your change."

func (i sidebarIntent) conflict(previous *sidebarEdit, matches func(sidebarEdit) bool) bool {
	return i.Expected != nil && !matches(*i.Expected) && !matches(i.Edit) && (previous == nil || !matches(*previous))
}

func (b *FixtureMetadataBackend) executeSidebar(ctx context.Context, i sidebarIntent, previous *sidebarEdit, replay bool) (sidebarResult, error) {
	if i.Edit.Type != "task" {
		return b.SidebarBoss.execute(ctx, i, previous, replay)
	}
	row, err := b.Sessions.Get(i.Edit.ID)
	if err != nil {
		return sidebarResult{}, err
	}
	if row == nil {
		return sidebarResult{Type: "removed"}, nil
	}
	matches := func(edit sidebarEdit) bool { return i.Edit.sameField(edit) && edit.task.MatchesSidebar(row) }
	if replay || (i.Edit.task.Kind() != "rename" && matches(i.Edit)) {
		return sidebarResult{Type: "task", Session: fixtureMetadataProjection(row)}, nil
	}
	if i.conflict(previous, matches) {
		return blockedSidebar(sidebarConflict), nil
	}
	var revision uint64
	if v := row["metadata_revision"]; v != nil {
		if err := json.Unmarshal(v, &revision); err != nil {
			return sidebarResult{}, err
		}
	}
	if i.Revision != nil && *i.Revision != revision {
		return blockedSidebar(sidebarTaskConflict), nil
	}
	update := storage.TaskMetadataUpdate{SessionID: i.Edit.ID, Edit: i.Edit.task}
	raw, err := b.updateMetadataLocked(ctx, []storage.TaskMetadataUpdate{update}, func(current map[string]json.RawMessage) error {
		var observed uint64
		if v := current["metadata_revision"]; v != nil {
			if err := json.Unmarshal(v, &observed); err != nil {
				return err
			}
		}
		if observed != revision {
			return storage.ErrSessionWriteConflict
		}
		return nil
	}, b.Sessions.ApplyTaskMetadataChanges)
	if err != nil {
		return sidebarResult{}, err
	}
	var ack struct {
		Payload struct{ Sessions []map[string]json.RawMessage }
	}
	if json.Unmarshal(raw, &ack) != nil || len(ack.Payload.Sessions) == 0 {
		return sidebarResult{}, errors.New("missing sidebar acknowledgement")
	}
	return sidebarResult{Type: "task", Session: ack.Payload.Sessions[0]}, nil
}

type SidebarBoss struct {
	DB   *sql.DB
	Gate *boss.PromptAuthorityGate
}

func (b *SidebarBoss) execute(ctx context.Context, i sidebarIntent, previous *sidebarEdit, replay bool) (sidebarResult, error) {
	if b == nil {
		return blockedSidebar("Enable Boss on the owning host before synchronizing deliverable changes."), nil
	}
	release, err := b.Gate.TryMutation()
	if err != nil {
		return sidebarResult{}, err
	}
	defer release()
	raw, revision, err := boss.ReadSnapshot(ctx, b.DB)
	if err != nil {
		return sidebarResult{}, err
	}
	if len(raw) == 0 {
		return sidebarResult{Type: "removed"}, nil
	}
	current := sidebarResult{Type: "deliverables", State: raw}
	if replay {
		return current, nil
	}
	var state map[string]json.RawMessage
	var rows []map[string]json.RawMessage
	var version uint64
	if json.Unmarshal(raw, &state) != nil || json.Unmarshal(state["revision"], &version) != nil || json.Unmarshal(state["deliverables"], &rows) != nil {
		return sidebarResult{}, errors.New("invalid Boss deliverables")
	}
	var target map[string]json.RawMessage
	for _, row := range rows {
		var id string
		if json.Unmarshal(row["id"], &id) == nil && id == i.Edit.ID {
			target = row
			break
		}
	}
	if target == nil {
		return sidebarResult{Type: "removed"}, nil
	}
	field, value := i.Edit.deliverable()
	present := len(target[field]) != 0 && string(target[field]) != "null"
	matches := func(e sidebarEdit) bool {
		if !e.sameField(i.Edit) {
			return false
		}
		_, v := e.deliverable()
		return present == v
	}
	if matches(i.Edit) {
		return current, nil
	}
	if i.conflict(previous, matches) {
		return blockedSidebar(sidebarConflict), nil
	}
	if i.Revision != nil && *i.Revision != version {
		return blockedSidebar("Deliverables changed elsewhere. Refresh before applying your change."), nil
	}
	now, _ := json.Marshal(time.Now().Unix())
	if value {
		target[field] = now
	} else {
		delete(target, field)
		if field == "dormantAt" {
			target["updatedAt"] = now
		}
	}
	if version < math.MaxUint64 {
		version++
	}
	state["revision"], _ = json.Marshal(version)
	state["deliverables"], err = json.Marshal(rows)
	if err != nil {
		return sidebarResult{}, err
	}
	next, err := json.Marshal(state)
	if err != nil {
		return sidebarResult{}, err
	}
	if _, err = boss.SaveSnapshot(ctx, b.DB, &revision, next); err != nil {
		return sidebarResult{}, err
	}
	return sidebarResult{Type: "deliverables", State: next}, nil
}

func (e sidebarEdit) deliverable() (string, bool) {
	switch e.Type {
	case "deliverablePin":
		return "pinnedAt", *e.Pinned
	case "deliverableDormant":
		return "dormantAt", *e.Dormant
	default:
		return "archivedAt", *e.Archived
	}
}
