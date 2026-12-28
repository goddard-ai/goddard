package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func ArchiveAuthority(db *sql.DB, enabled func() bool) func(context.Context, string) (bool, error) {
	return func(ctx context.Context, id string) (bool, error) {
		if !enabled() {
			return false, errors.New("agent tools are disabled")
		}
		scope, err := boss.ReadSearchAuthority(ctx, db, id)
		return scope.AllProjects, err
	}
}

type archiveTarget struct{ id, title, project string }

func archivePermission(id string, tasks []archiveTarget, reason string) (json.RawMessage, error) {
	title, key, args := "Archive "+tasks[0].title+"?", "archive.confirm_title_named", map[string]string{"name": tasks[0].title}
	if len(tasks) > 1 {
		count := strconv.Itoa(len(tasks))
		title, key, args = "Archive "+count+" tasks?", "session.agent_archive_request_many", map[string]string{"count": count}
	}
	var labels []string
	for n, t := range tasks {
		if n == 5 {
			labels = append(labels, "…")
			break
		}
		label := "“" + t.title + "”"
		if t.project != "" {
			label += " (" + t.project + ")"
		}
		labels = append(labels, label)
	}
	list := strings.Join(labels, ", ")
	detail, detailKey, detailArgs := "The agent wants to archive "+list+".", "session.agent_archive_request_detail", map[string]string{"tasks": list}
	if reason != "" {
		detail += "\nReason: " + reason
		detailKey += "_reason"
		detailArgs["reason"] = reason
	}
	return json.Marshal(map[string]any{"requestId": id, "title": title, "titleI18n": map[string]any{"key": key, "args": args}, "detail": detail, "detailI18n": map[string]any{"key": detailKey, "args": detailArgs},
		"options": []any{
			map[string]any{"id": "archive", "label": "Archive", "labelI18n": map[string]string{"key": "session.archive"}, "allow": true},
			map[string]any{"id": "deny", "label": "Deny", "labelI18n": map[string]string{"key": "common.deny"}, "allow": false},
		}})
}

func (b *FixtureMetadataBackend) archiveTargets(ctx context.Context, agent string, ids []string) ([]archiveTarget, error) {
	if b.ArchiveAuthority == nil || b.runtime == nil || b.Sessions == nil {
		return nil, errors.New("archive proposals unavailable")
	}
	all, err := b.ArchiveAuthority(ctx, agent)
	if err != nil {
		return nil, err
	}
	projects, sessions := b.Sessions.CatalogSnapshot()
	rows := make(map[string]storage.SessionListEntry, len(sessions))
	for _, row := range sessions {
		rows[forkString(row.Projection, "id")] = row
	}
	if rows[agent].Projection == nil {
		return nil, fmt.Errorf("task %s is unknown to the daemon", agent)
	}
	project := forkString(rows[agent].Projection, "project_id")
	var result []archiveTarget
	for _, id := range ids {
		row := rows[id].Projection
		if row == nil {
			return nil, fmt.Errorf("task %s is unknown to the daemon", id)
		}
		pid := forkString(row, "project_id")
		if !all && (project == "" || pid != project) {
			return nil, fmt.Errorf("task %s is outside this task's project", id)
		}
		if forkString(row, "side_chat_of") != "" {
			return nil, fmt.Errorf("task %s is a side chat — propose its parent task instead", id)
		}
		if raw := row["archived_at"]; len(raw) > 0 && string(raw) != "null" {
			return nil, fmt.Errorf("task %s is already archived", id)
		}
		if !rows[id].Started {
			return nil, fmt.Errorf("task %s has not started", id)
		}
		target := archiveTarget{id: id, title: responseDisplayTitle(row)}
		if all {
			for _, p := range projects {
				if p.ID == pid {
					target.project = p.Name
					break
				}
			}
		}
		result = append(result, target)
	}
	return result, nil
}

func (b *FixtureMetadataBackend) proposeArchive(ctx context.Context, req transport.Request, agent string) (json.RawMessage, error) {
	caller, err := wireuuid.Normalize(agent)
	if err != nil || caller == nilTask {
		return nil, errors.New("archive proposals require a scoped task credential")
	}
	if req.StableIngress && !req.DeferredIngress {
		return nil, errors.New("agent archive requires deferred ingress")
	}
	var cmd struct {
		TaskIDs []string
		Reason  string
	}
	if json.Unmarshal(req.Command, &cmd) != nil || len(cmd.TaskIDs) == 0 || len(cmd.TaskIDs) > 32 {
		return nil, errors.New("an archive proposal names between 1 and 32 tasks")
	}
	reason := strings.TrimSpace(cmd.Reason)
	if utf8.RuneCountInString(reason) > 1024 {
		return nil, errors.New("an archive reason is at most 1024 characters")
	}
	var ids []string
	seen := map[string]bool{}
	for _, raw := range cmd.TaskIDs {
		id, err := wireuuid.Normalize(raw)
		if err != nil {
			return nil, err
		}
		if !seen[id] {
			ids = append(ids, id)
			seen[id] = true
		}
	}
	targets, err := b.archiveTargets(ctx, caller, ids)
	if err != nil {
		return nil, err
	}
	if err = b.runtime.requestArchive(ctx, req, caller, targets, reason); err != nil {
		return nil, err
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	current, err := b.archiveTargets(ctx, caller, ids)
	if err != nil {
		return nil, err
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	edit, err := storage.DecodeTaskMetadataEdit(json.RawMessage(fmt.Sprintf(`{"type":"archive","archived_at":%d}`, now)))
	if err != nil {
		return nil, err
	}
	var updates []storage.TaskMetadataUpdate
	for n, target := range current {
		if target != targets[n] {
			return nil, errors.New("archive target changed during approval")
		}
		updates = append(updates, storage.TaskMetadataUpdate{SessionID: target.id, Edit: edit})
	}
	save := b.Sessions.ApplyTaskMetadataChanges
	if req.StableIngress {
		save = func(ctx context.Context, changes []storage.LiveSessionChange, removals []map[string]json.RawMessage) error {
			return b.Sessions.ApplyDeferredAgentArchive(ctx, caller, req.RequestID, req.Command, changes, removals)
		}
	}
	if _, err = b.updateMetadataLocked(ctx, updates, nil, save); err != nil {
		return nil, err
	}
	if req.StableIngress && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func (b *StableRuntimeBackend) requestArchive(ctx context.Context, req transport.Request, caller string, targets []archiveTarget, reason string) error {
	b.mu.Lock()
	route := b.routes[caller]
	b.mu.Unlock()
	if route == nil || b.Hub == nil || req.StableIngress && route.runtime != req.RuntimeID {
		return fmt.Errorf("task %s has no running runtime to show the request", caller)
	}
	id, err := runtimeUUID()
	if err != nil {
		return err
	}
	id = "agent-archive-" + id
	payload, err := archivePermission(id, targets, reason)
	if err != nil {
		return err
	}
	result, err := b.Hub.ParkAgentPermission(caller, route.runtime, id, payload)
	if err != nil {
		return err
	}
	select {
	case <-ctx.Done():
		b.Hub.CancelAgentPermission(caller, route.runtime, id)
		return ctx.Err()
	case option := <-result:
		if option == nil {
			return errors.New("the archive request went unanswered")
		}
		if *option != "archive" {
			return errors.New("the archive proposal was declined")
		}
		return nil
	}
}
