package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type WireframeBackend struct {
	DB           *sql.DB
	Sessions     *storage.LiveSessions
	Hub          *transport.Hub
	Root         string
	ReadSettings func() ([]byte, error)
	Fallback     transport.RequestBackend
}

func (b *WireframeBackend) workspace(ctx context.Context, task string) (string, error) {
	row, err := b.Sessions.Get(task)
	if err != nil {
		return "", err
	}
	if row == nil {
		return "", fmt.Errorf("unknown task %s", task)
	}
	var id string
	if json.Unmarshal(row["project_id"], &id) != nil {
		return "", errors.New("task has no project")
	}
	projects, _ := b.Sessions.CatalogSnapshot()
	var path string
	for _, project := range projects {
		if project.ID == id {
			path = project.Path
			break
		}
	}
	if path == "" {
		return "", errors.New("task has no project")
	}
	var workspace struct{ Kind, Path string }
	if len(row["workspace"]) > 0 && json.Unmarshal(row["workspace"], &workspace) != nil {
		return "", errors.New("invalid task workspace")
	}
	if workspace.Kind == "worktree" {
		path = workspace.Path
	}
	role, err := boss.ReadProjectSubmissionRole(ctx, b.DB, task)
	if err != nil {
		return "", err
	}
	if role.Planning {
		path = filepath.Join(b.Root, "boss", "files")
	}
	if !filepath.IsAbs(path) {
		return "", errors.New("invalid task workspace")
	}
	return path, nil
}

func readWireframe(root *os.Root, path string) (string, error) {
	info, err := root.Stat(path)
	if err != nil {
		return "", err
	}
	if !info.Mode().IsRegular() {
		return "", errors.New("wireframe must be a regular file")
	}
	f, err := root.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	raw, err := io.ReadAll(io.LimitReader(f, (1<<20)+1))
	if err != nil {
		return "", err
	}
	if len(raw) > 1<<20 {
		return "", errors.New("wireframe exceeds the 1 MiB limit")
	}
	if !utf8.Valid(raw) {
		return "", errors.New("stream did not contain valid UTF-8")
	}
	return string(raw), nil
}

func (b *WireframeBackend) Handle(ctx context.Context, req transport.Request, agent string) (json.RawMessage, error) {
	var cmd struct {
		Type, Path         string
		Document, Revision *string
		Operation          json.RawMessage
	}
	var header struct{ Type string }
	if json.Unmarshal(req.Command, &header) != nil || (header.Type != "agentWireframe" && header.Type != "wireframeComments") {
		return b.Fallback.Handle(ctx, req, agent)
	}
	if err := json.Unmarshal(req.Command, &cmd); err != nil {
		return nil, err
	}
	preview := cmd.Type == "agentWireframe"
	var settings struct {
		Tools   bool `json:"agent_tools_enabled"`
		Enabled bool `json:"wireframes_experiment_enabled"`
	}
	raw, err := b.ReadSettings()
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(raw, &settings); err != nil {
		return nil, err
	}
	if (agent != "" || preview) && !settings.Tools {
		return nil, errors.New("agent session commands are disabled on this daemon")
	}
	if preview && agent == "" {
		return nil, errors.New("wireframes require a scoped task credential")
	}
	if !settings.Enabled {
		return nil, errors.New("enable Wireframes in Settings → Experiments first")
	}
	task := req.SessionID
	if agent != "" {
		if !preview && task != "00000000-0000-0000-0000-000000000000" && task != agent {
			return nil, errors.New("wireframe comments must belong to the calling task")
		}
		task = agent
	}
	lower := strings.ToLower(cmd.Path)
	isHTML := strings.HasSuffix(lower, ".wireframe.html")
	if !isHTML && !strings.HasSuffix(lower, ".wireframe.json") {
		return nil, errors.New("wireframe paths must end in .wireframe.json or .wireframe.html")
	}
	relative := strings.ReplaceAll(cmd.Path, `\`, "/")
	if strings.HasPrefix(relative, "/") || (len(relative) > 1 && relative[1] == ':') || slices.Contains(strings.Split(relative, "/"), "..") {
		return nil, errors.New("map paths must be relative to the session workspace")
	}
	path := filepath.ToSlash(filepath.Clean(relative))
	dir, err := b.workspace(ctx, task)
	if err != nil {
		return nil, err
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	content, err := readWireframe(root, path)
	if err != nil {
		return nil, err
	}
	var parsed *wireframeHTML
	if isHTML {
		parsed, err = parseWireframeHTML(content)
	} else if preview {
		err = validateWireframeJSON(content)
	} else {
		return nil, errors.New("anchored comment threads require an HTML wireframe")
	}
	if err != nil {
		return nil, err
	}
	if preview {
		b.Hub.BroadcastWireframePreview(task, path)
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if cmd.Document != nil && *cmd.Document != parsed.id {
		return nil, errors.New("wireframe document identity changed; reload the preview before commenting")
	}
	var op storage.WireframeOperation
	if err = json.Unmarshal(cmd.Operation, &op); err != nil {
		return nil, err
	}
	switch op.Type {
	case "list", "add":
	case "reply", "get", "read", "resolve":
		op.Thread, err = wireuuid.Normalize(op.Thread)
		if err != nil {
			return nil, err
		}
		if op.Type == "read" {
			op.Message, err = wireuuid.Normalize(op.Message)
			if err != nil {
				return nil, err
			}
		}
	default:
		return nil, errors.New("unknown wireframe comment operation")
	}
	doc := storage.WireframeDocument{Task: task, ID: parsed.id, Path: path, Revision: parsed.revision, Actor: "user"}
	if agent != "" {
		doc.Actor = "agent:" + agent
	}
	doc.PreviousGone = func(old string) bool { _, err := root.Stat(old); return errors.Is(err, os.ErrNotExist) }
	doc.Label = func(screen string, anchor *string) (string, error) {
		if cmd.Revision != nil && *cmd.Revision != parsed.revision {
			return "", errors.New("wireframe changed on disk; save or reload the preview before starting a thread")
		}
		labels := parsed.screens[screen]
		if labels == nil {
			return "", errors.New("unknown wireframe screen")
		}
		if anchor == nil {
			return labels[""], nil
		}
		label, ok := labels[*anchor]
		if !ok || *anchor == "" {
			return "", errors.New("unknown wireframe anchor")
		}
		return label, nil
	}
	page, err := storage.WireframeComments(ctx, b.DB, doc, op)
	if err != nil {
		return nil, err
	}
	if op.Type != "list" && op.Type != "get" {
		b.Hub.BroadcastWireframeComments(task, parsed.id)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "wireframeComments", "page": page}})
}
