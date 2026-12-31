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
	"sort"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const maxWorkspaceBinaryBytes int64 = 32 * 1024 * 1024

// WorkspaceFileBackend implements workspace file and directory RPCs.
// Like the Rust daemon, the root is client-selected and symlinks are followed;
// these operations are not a sandbox and must remain unavailable to agents.
type WorkspaceFileBackend struct {
	CommandProbe           *FixtureProviderProbeBackend
	Fallback               transport.RequestBackend
	DB                     *sql.DB
	Sessions               *storage.LiveSessions
	checkpointCaptures     workspaceCheckpointAdmission
	integrations           repositoryIntegrationGate
	landingQueue           *landingQueue
	OnLandingActivity      func(error)
	RecoverTaskWorkspace   func(context.Context, json.RawMessage) (json.RawMessage, error)
	NoteRepoActivity       func()
	NotifyReview           func(origin string, notes bool)
	NotifyPush             func(origin string, branches []string)
	ReadSubmissionSettings func() ([]byte, error)
	SubmissionDataRoot     string
	SubmissionProjectless  *storage.ProjectlessStore
	backups                repositoryIntegrationGate
}

func (b *WorkspaceFileBackend) Handle(ctx context.Context, request transport.Request, agent string) (response json.RawMessage, err error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	switch kind {
	case "getProjectSyncInfo", "pushProjectSync", "pullProjectSync":
		if agent != "" {
			return nil, errors.New("project sync requires user authority")
		}
		return b.projectSync(ctx, kind, request.Command)
	case "loadSkills", "trashSkills", "setSkillsEnabled":
		return handleSkills(ctx, kind, request.Command, agent)
	}
	if kind == "agentMergeSubmit" && b.ReadSubmissionSettings != nil {
		return b.agentMergeSubmit(ctx, request, agent)
	}
	if b.ReadSubmissionSettings != nil {
		switch kind {
		case "inspectMergeSubmitBackup", "configureMergeSubmitBackup", "retryMergeSubmitBackup":
			if agent != "" {
				return nil, errors.New("backup settings and retry require user authority")
			}
			return b.mergeSubmitBackup(ctx, kind, request.Command)
		}
	}
	if kind != "workspace" {
		return b.fallback(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	op, err := exactObject(fields["operation"], "type")
	if err != nil {
		return nil, err
	}
	var action string
	if json.Unmarshal(op["type"], &action) != nil {
		return nil, errors.New("invalid workspace operation")
	}
	if action == "inspectCheckoutStatus" || action == "captureTurnStart" {
		ctx = subprocess.WithInteractive(ctx, action)
	}
	switch action {
	case "commit", "push", "pushBase", "land", "rebaseOnto":
		defer func() {
			if err == nil && b.NoteRepoActivity != nil {
				b.NoteRepoActivity()
			}
		}()
	}
	switch action {
	case "qaDefaults", "qaStart", "qaFinish", "qaCheck", "qaPromote":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceQA(ctx, action, fields["operation"])
	case "listNotifications", "markNotificationRead", "markNotificationDone", "markRepoNotificationsRead", "markAllNotificationsRead":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return newGHClient("").notifications(ctx, action, fields["operation"], nil)
	case "listPullRequests", "listRepoPullRequests", "getPullRequest", "fetchPullRequestHead", "listIssues", "getIssue", "createIssue", "postWorkItemComment", "resolveGitHubRepo", "listGitHubActivity", "getGitHubRelease", "getGitHubWorkflowRun":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceGitHub(ctx, action, fields["operation"])
	case "listIssueTemplates":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return listIssueTemplates(ctx, fields["operation"])
	case "discoverSlashCommands":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.discoverSlashCommands(ctx, fields["operation"])
	case "recoverTaskWorkspace":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if b.RecoverTaskWorkspace == nil {
			return nil, errors.New("task workspace recovery requires the session daemon")
		}
		return b.RecoverTaskWorkspace(ctx, fields["operation"])
	case "createWorktreeFromCheckout", "resetWorktree", "removeWorktree", "ensureWorktree":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.worktreeLifecycle(ctx, action, fields["operation"])
	case "createProjectlessWorkspace", "migrateProjectlessWorkspace", "archiveProjectlessWorkspace", "restoreProjectlessWorkspace", "deleteProjectlessWorkspace":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if b.SubmissionProjectless == nil {
			return nil, errors.New("projectless workspace store unavailable")
		}
		return b.workspaceProjectless(ctx, action, fields["operation"])
	case "startLanding", "landingJob", "landingQueue", "landingSnapshot", "cancelQueuedLanding":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if b.landingQueue == nil {
			return b.fallback(ctx, request, agent)
		}
		return b.handleLandingQueue(ctx, action, request.SessionID, fields["operation"])
	case "land", "rebaseOnto", "abortSync":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		if action == "land" {
			if b.landingQueue != nil {
				return b.handleLandingQueue(ctx, action, request.SessionID, fields["operation"])
			}
			return b.workspaceLandOperation(ctx, request.SessionID, fields["operation"], nil)
		}
		return b.workspaceIntegrationOperation(ctx, action, fields["operation"])
	case "captureRef", "captureCommittedRef", "restoreRef", "deleteRef":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceSnapshotOperation(ctx, action, fields["operation"])
	case "inspectTurnLand", "captureTurnStart", "captureTurn", "hasRef", "sessionTurnRefs", "copySessionRefs", "deleteTurnRefsAfter", "deleteSessionRefs":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceCheckpointOperation(ctx, action, fields["operation"])
	case "fileDiff", "commitDiff", "collectReviewDiff":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceDiffOperation(ctx, action, fields["operation"])
	case "reviewQueue", "reviewApprove", "reviewReject", "reviewPromote":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceReview(ctx, action, fields["operation"])
	case "listCommits", "listBaseCommits", "listUpstreamCommits", "searchCommits", "commitEntry":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceHistoryOperation(ctx, action, fields["operation"])
	case "generateCommitMessage", "generateSessionTitle", "generateTerminalCommand":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceGenerate(ctx, action, fields["operation"])
	case "commit", "push", "basePushState", "pushBase", "syncBase", "fetchUpstream", "pullUpstream":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return b.workspaceUpstream(ctx, action, fields["operation"])
	case "fetchRemote", "deleteBranches", "pruneWorktrees", "repairWorktrees":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceRepositoryMutation(ctx, action, fields["operation"])
	case "inspectReclaimable", "reclaimPaths":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceReclaim(ctx, action, fields["operation"])
	case "resolveRemoteFile", "inspectArchivePreview", "inspectCommit", "discardFile", "ignoreFile", "inspectCheckoutStatus", "inspectGitPanel", "readFileAtRef", "stageFile", "unstageFile":
		if agent != "" {
			return nil, errors.New("an agent credential may only run agent commands")
		}
		return workspaceCheckoutOperation(ctx, action, fields["operation"])
	}
	if action != "resolveReferenceWorkspace" && action != "resolveReferenceFile" && action != "readTextFile" && action != "readBinaryFile" && action != "writeTextFile" && action != "listTree" && action != "browseDirectory" && action != "listProjectFiles" && action != "searchDirectories" && action != "inspectBranchMetadata" && action != "inspectUpstreamStatus" && action != "inspectBranches" && action != "gitCommonDir" && action != "listWorktrees" && action != "listRepoBranches" && action != "checkoutBranch" && action != "createWorktree" {
		return b.fallback(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	op, err = exactObject(fields["operation"], "type", "context", "root", "relative_path", "content", "expanded_paths", "path", "cap", "listing", "roots", "max_depth", "cwd", "identity_only", "skip_status", "branch", "create", "project_path", "name", "base_ref", "sync_default_branch", "sync_branches")
	if err != nil {
		return nil, err
	}
	if action == "resolveReferenceWorkspace" || action == "resolveReferenceFile" {
		reference, err := parseReferenceContext(op["context"])
		if err != nil {
			return nil, err
		}
		path := reference.workspace()
		if action == "resolveReferenceFile" {
			var target string
			if err := requiredWorkspaceString(op, "path", &target); err != nil {
				return nil, err
			}
			path = reference.file(ctx, target)
		}
		return workspaceResult(map[string]any{"type": "referenceWorkspace", "path": path})
	}
	if action == "createWorktree" {
		var project string
		if err := requiredWorkspaceString(op, "project_path", &project); err != nil {
			return nil, err
		}
		var name, base *string
		for key, dest := range map[string]**string{"name": &name, "base_ref": &base} {
			if raw, ok := op[key]; ok && json.Unmarshal(raw, dest) != nil {
				return nil, fmt.Errorf("invalid %s", key)
			}
		}
		var syncDefault bool
		if raw, ok := op["sync_default_branch"]; ok && (string(raw) == "null" || json.Unmarshal(raw, &syncDefault) != nil) {
			return nil, errors.New("invalid sync_default_branch")
		}
		var syncBranches []string
		if raw, ok := op["sync_branches"]; ok {
			var entries []json.RawMessage
			if json.Unmarshal(raw, &entries) != nil || entries == nil {
				return nil, errors.New("invalid sync_branches")
			}
			for _, entry := range entries {
				var value string
				if string(entry) == "null" || json.Unmarshal(entry, &value) != nil {
					return nil, errors.New("invalid sync branch")
				}
				syncBranches = append(syncBranches, value)
			}
		}
		created, err := createWorkspaceWorktree(ctx, project, name, base, syncDefault, syncBranches)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "worktreeCreated", "worktree": created})
	}
	if action == "checkoutBranch" {
		var cwd, branch string
		if err := requiredWorkspaceString(op, "cwd", &cwd); err != nil {
			return nil, err
		}
		if err := requiredWorkspaceString(op, "branch", &branch); err != nil {
			return nil, err
		}
		var create bool
		raw, ok := op["create"]
		if !ok || string(raw) == "null" || json.Unmarshal(raw, &create) != nil {
			return nil, errors.New("invalid branch create flag")
		}
		snapshot, err := checkoutWorkspaceBranch(ctx, cwd, branch, create)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "branchChanged", "snapshot": snapshot})
	}
	if action == "gitCommonDir" || action == "listWorktrees" || action == "listRepoBranches" {
		var cwd string
		if err := requiredWorkspaceString(op, "cwd", &cwd); err != nil {
			return nil, err
		}
		switch action {
		case "gitCommonDir":
			dir, err := gitCommonDir(ctx, cwd)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "gitCommonDir", "dir": dir})
		case "listWorktrees":
			var skip bool
			if raw, ok := op["skip_status"]; ok && (string(raw) == "null" || json.Unmarshal(raw, &skip) != nil) {
				return nil, errors.New("invalid skip_status")
			}
			entries, err := listRepoWorktrees(ctx, cwd, skip)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "repoWorktrees", "entries": entries})
		default:
			entries, err := listRepoBranches(ctx, cwd)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "repoBranches", "entries": entries})
		}
	}
	if action == "inspectBranchMetadata" || action == "inspectUpstreamStatus" || action == "inspectBranches" {
		var cwd string
		if err := requiredWorkspaceString(op, "cwd", &cwd); err != nil {
			return nil, err
		}
		branchCtx, cancel := branchContext(ctx)
		defer cancel()
		switch action {
		case "inspectBranchMetadata":
			var identityOnly bool
			if raw, ok := op["identity_only"]; ok && (string(raw) == "null" || json.Unmarshal(raw, &identityOnly) != nil) {
				return nil, errors.New("invalid identity_only")
			}
			snapshot, err := inspectBranchMetadata(branchCtx, cwd, identityOnly)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "branchMetadata", "snapshot": snapshot})
		case "inspectUpstreamStatus":
			snapshot, err := inspectBranchUpstream(branchCtx, cwd)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "upstreamStatus", "snapshot": snapshot})
		default:
			snapshot, err := inspectBranches(branchCtx, cwd)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "branches", "snapshot": snapshot})
		}
	}
	if action == "searchDirectories" {
		var rawRoots []json.RawMessage
		if raw, ok := op["roots"]; !ok || json.Unmarshal(raw, &rawRoots) != nil || rawRoots == nil {
			return nil, errors.New("invalid workspace roots")
		}
		roots := make([]string, len(rawRoots))
		for i, raw := range rawRoots {
			if string(raw) == "null" || json.Unmarshal(raw, &roots[i]) != nil {
				return nil, errors.New("invalid workspace root")
			}
		}
		var depth, cap uint64
		for name, dest := range map[string]*uint64{"max_depth": &depth, "cap": &cap} {
			raw, ok := op[name]
			if !ok || string(raw) == "null" || json.Unmarshal(raw, dest) != nil {
				return nil, fmt.Errorf("invalid workspace %s", name)
			}
		}
		return workspaceResult(map[string]any{"type": "directories", "paths": searchWorkspaceDirectories(ctx, roots, depth, cap)})
	}
	if action == "browseDirectory" {
		var path *string
		if value, ok := op["path"]; ok && json.Unmarshal(value, &path) != nil {
			return nil, errors.New("invalid workspace path")
		}
		return browseWorkspaceDirectory(path)
	}
	var root, relative string
	if err = requiredWorkspaceString(op, "root", &root); err != nil {
		return nil, err
	}
	if action == "listProjectFiles" {
		var cap uint64
		raw, ok := op["cap"]
		if !ok || string(raw) == "null" || json.Unmarshal(raw, &cap) != nil {
			return nil, errors.New("invalid workspace cap")
		}
		listing, err := decodeProjectListing(op["listing"])
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "projectFiles", "entries": listProjectFiles(ctx, root, int(min(cap, projectFileCap)), listing)})
	}
	if action == "listTree" {
		var entries []json.RawMessage
		if raw, exists := op["expanded_paths"]; !exists || json.Unmarshal(raw, &entries) != nil || entries == nil {
			return nil, errors.New("invalid workspace expanded_paths")
		}
		expanded := make([]string, len(entries))
		for i, raw := range entries {
			if string(raw) == "null" || json.Unmarshal(raw, &expanded[i]) != nil {
				return nil, errors.New("invalid workspace expanded_paths")
			}
		}
		return workspaceResult(map[string]any{"type": "workingTree", "entries": listWorkspaceTree(root, expanded)})
	}
	if err = requiredWorkspaceString(op, "relative_path", &relative); err != nil {
		return nil, err
	}
	path, err := workspaceFilePath(root, relative)
	if err != nil {
		return nil, err
	}
	var result map[string]any
	switch action {
	case "readTextFile":
		data, err := os.ReadFile(path)
		if err != nil {
			return nil, err
		}
		if !utf8.Valid(data) {
			return nil, errors.New("stream did not contain valid UTF-8")
		}
		result = map[string]any{"type": "textFile", "content": string(data)}
	case "readBinaryFile":
		f, err := os.Open(path)
		if err != nil {
			return nil, err
		}
		defer f.Close()
		info, err := f.Stat()
		if err != nil {
			return nil, err
		}
		if info.Size() > maxWorkspaceBinaryBytes {
			return nil, fmt.Errorf("file is too large to preview (%d bytes, limit %d)", info.Size(), maxWorkspaceBinaryBytes)
		}
		data, err := io.ReadAll(io.LimitReader(f, maxWorkspaceBinaryBytes+1))
		if err != nil {
			return nil, err
		}
		if int64(len(data)) > maxWorkspaceBinaryBytes {
			return nil, errors.New("file grew past the preview size limit while reading")
		}
		result = map[string]any{"type": "file", "data": data}
	case "writeTextFile":
		var content string
		if err = requiredWorkspaceString(op, "content", &content); err != nil {
			return nil, err
		}
		if err = os.WriteFile(path, []byte(content), 0666); err != nil {
			return nil, err
		}
		result = map[string]any{"type": "ack"}
	}
	return workspaceResult(result)
}

func (b *WorkspaceFileBackend) fallback(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}

func requiredWorkspaceString(fields map[string]json.RawMessage, name string, out *string) error {
	value, ok := fields[name]
	if !ok || string(value) == "null" || json.Unmarshal(value, out) != nil {
		return fmt.Errorf("invalid workspace %s", name)
	}
	return nil
}

// Rust Path::components discards repeated separators and interior dot
// components, but retains a leading dot and all parent components.
func workspaceFilePath(root, relative string) (string, error) {
	if relative == "" || filepath.IsAbs(relative) || filepath.VolumeName(relative) != "" || strings.IndexByte(relative, 0) >= 0 {
		return "", errors.New("workspace path must be a non-empty relative path")
	}
	parts := strings.Split(relative, string(filepath.Separator))
	normal := false
	for _, part := range parts {
		if part == "" {
			continue
		}
		if part == ".." || (part == "." && !normal) {
			return "", errors.New("workspace path must be a non-empty relative path")
		}
		if part != "." {
			normal = true
		}
	}
	if !normal {
		return "", errors.New("workspace path must be a non-empty relative path")
	}
	return filepath.Join(root, relative), nil
}

func workspaceResult(result map[string]any) (json.RawMessage, error) {
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "workspace", "result": result}})
}

type workspaceTreeEntry struct {
	RelativePath string `json:"relativePath"`
	AbsolutePath string `json:"absolutePath"`
	Name         string `json:"name"`
	IsDir        bool   `json:"isDir"`
	Expanded     bool   `json:"expanded"`
	Depth        int    `json:"depth"`
}

func listWorkspaceTree(root string, paths []string) []workspaceTreeEntry {
	expanded := make(map[string]bool, len(paths))
	for _, p := range paths {
		expanded[workspacePathKey(p)] = true
	}
	result := make([]workspaceTreeEntry, 0)
	var visit func(string, string, int)
	visit = func(dir, relative string, depth int) {
		f, err := os.Open(dir)
		if err != nil {
			return
		}
		children, _ := f.ReadDir(-1)
		_ = f.Close()
		children = filterWorkspaceEntries(children)
		sort.SliceStable(children, func(i, j int) bool {
			a, b := children[i], children[j]
			if a.IsDir() != b.IsDir() {
				return a.IsDir()
			}
			return strings.ToLower(a.Name()) < strings.ToLower(b.Name())
		})
		for _, child := range children {
			name := strings.ToValidUTF8(child.Name(), "�")
			absolute := workspaceJoin(dir, child.Name())
			rel := filepath.Join(relative, name)
			opened := child.IsDir() && expanded[workspacePathKey(absolute)]
			result = append(result, workspaceTreeEntry{RelativePath: rel, AbsolutePath: absolute, Name: name, IsDir: child.IsDir(), Expanded: opened, Depth: depth})
			if opened {
				visit(absolute, rel, depth+1)
			}
		}
	}
	visit(root, "", 0)
	return result
}

func filterWorkspaceEntries(entries []os.DirEntry) []os.DirEntry {
	out := entries[:0]
	for _, entry := range entries {
		if entry.Name() != ".git" {
			out = append(out, entry)
		}
	}
	return out
}

func browseWorkspaceDirectory(requested *string) (json.RawMessage, error) {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return nil, errors.New("home directory is unavailable")
	}
	path := home
	if requested != nil {
		path = *requested
	}
	if path == "" {
		return nil, errors.New("could not open directory")
	}
	path, err = filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	path, err = filepath.EvalSymlinks(path)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(path)
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		return nil, fmt.Errorf("not a directory: %s", path)
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	children, _ := f.ReadDir(-1)
	_ = f.Close()
	entries := make([]workspaceTreeEntry, 0, len(children))
	for _, child := range children {
		absolute := filepath.Join(path, child.Name())
		info, err := os.Stat(absolute)
		if err != nil {
			continue
		}
		name := strings.ToValidUTF8(child.Name(), "�")
		entries = append(entries, workspaceTreeEntry{RelativePath: name, AbsolutePath: absolute, Name: name, IsDir: info.IsDir()})
	}
	sort.SliceStable(entries, func(i, j int) bool {
		if entries[i].IsDir != entries[j].IsDir {
			return entries[i].IsDir
		}
		return strings.ToLower(entries[i].Name) < strings.ToLower(entries[j].Name)
	})
	var parent *string
	if p := filepath.Dir(path); p != path {
		parent = &p
	}
	filesystemRoot := path
	for {
		p := filepath.Dir(filesystemRoot)
		if p == filesystemRoot {
			break
		}
		filesystemRoot = p
	}
	return workspaceResult(map[string]any{"type": "directory", "path": path, "parent": parent, "home": home, "filesystem_root": filesystemRoot, "entries": entries})
}

// Preserve the root's lexical spelling in returned paths, as PathBuf::join
// does. Git and UI callers can use those paths as identities.
func workspaceJoin(base, name string) string {
	if base == "" {
		return name
	}
	if strings.HasSuffix(base, string(filepath.Separator)) {
		return base + name
	}
	return base + string(filepath.Separator) + name
}

// Path equality skips repeated separators and interior dots, but does not
// resolve parent components. Resolving them could expand the wrong tree row.
func workspacePathKey(path string) string {
	volume := filepath.VolumeName(path)
	rest := strings.TrimPrefix(path, volume)
	absolute := strings.HasPrefix(rest, string(filepath.Separator))
	parts := strings.Split(rest, string(filepath.Separator))
	out := make([]string, 0, len(parts))
	for _, part := range parts {
		if part == "" {
			continue
		}
		if part == "." && (absolute || len(out) > 0) {
			continue
		}
		out = append(out, part)
	}
	key := volume
	if absolute {
		key += string(filepath.Separator)
	}
	return key + strings.Join(out, string(filepath.Separator))
}
