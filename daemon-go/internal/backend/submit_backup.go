package backend

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type submitBackupRemote struct {
	Name        string `json:"name"`
	Destination string `json:"destination"`
	Fingerprint string `json:"fingerprint"`
}

type submitBackupTarget struct {
	QABranch string             `json:"qaBranch"`
	Remote   submitBackupRemote `json:"remote"`
	Branch   string             `json:"branch"`
}

type submitBackupAttempt struct {
	SHA   string  `json:"sha"`
	Error *string `json:"error"`
}

type submitBackupState struct {
	Target       submitBackupTarget   `json:"target"`
	LastBackedUp *string              `json:"lastBackedUp"`
	Pending      *submitBackupAttempt `json:"pending"`
}

type submitBackupOutcome struct {
	Status string `json:"status"`
	Remote string `json:"remote"`
	Branch string `json:"branch"`
	Error  string `json:"error,omitempty"`
}

func (b *WorkspaceFileBackend) backupPath(id string) string {
	return filepath.Join(b.SubmissionDataRoot, "merge-submit-backups", id+".json")
}

func loadSubmitBackup(path string) (*submitBackupState, error) {
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	var state *submitBackupState
	if err != nil || json.Unmarshal(raw, &state) != nil || state == nil ||
		state.Target.QABranch == "" || state.Target.Branch == "" || state.Target.Remote.Name == "" ||
		state.Target.Remote.Fingerprint == "" || (state.Pending != nil && !submissionCommitID(state.Pending.SHA)) {
		return nil, errors.New("could not read Merge Submit backup state")
	}
	return state, nil
}

func saveSubmitBackup(path string, state *submitBackupState) error {
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return err
	}
	file, err := os.CreateTemp(filepath.Dir(path), ".merge-submit-backup-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	if err := json.NewEncoder(file).Encode(state); err != nil {
		_ = file.Close()
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	return os.Rename(file.Name(), path)
}

func inspectSubmitRemote(ctx context.Context, cwd, name string) (submitBackupRemote, error) {
	raw, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, "remote", "get-url", "--push", "--all", "--", name)
	if err != nil || raw.exitCode != 0 {
		return submitBackupRemote{}, errors.New("could not inspect the remote push destination")
	}
	address := strings.TrimSuffix(strings.TrimSuffix(string(raw.stdout), "\n"), "\r")
	if address == "" || strings.ContainsAny(address, "\r\n") || !utf8.ValidString(address) {
		return submitBackupRemote{}, errors.New("the remote must have one valid push URL")
	}
	display := address
	if strings.Contains(address, "://") {
		target, err := url.Parse(address)
		if err != nil {
			return submitBackupRemote{}, errors.New("the remote push URL is invalid")
		}
		target.User, target.RawQuery, target.Fragment, target.RawFragment, target.ForceQuery = nil, "", "", "", false
		display = target.String()
	} else if authority, path, ok := strings.Cut(address, ":"); ok && !strings.Contains(authority, "/") {
		display = authority[strings.LastIndex(authority, "@")+1:] + ":" + path
	}
	return submitBackupRemote{Name: name, Destination: display, Fingerprint: fmt.Sprintf("%x", sha256.Sum256([]byte(address)))}, nil
}

func confirmSubmitRemote(ctx context.Context, cwd string, expected submitBackupRemote) (submitBackupRemote, error) {
	remote, err := inspectSubmitRemote(ctx, cwd, expected.Name)
	if err != nil || remote.Fingerprint != expected.Fingerprint {
		return submitBackupRemote{}, errors.New("the remote push destination changed or is unavailable; confirm the backup destination again")
	}
	return remote, nil
}

func validateSubmitBackupBranch(ctx context.Context, cwd, branch string) error {
	if branch == "" || strings.HasPrefix(branch, "-") || strings.HasPrefix(branch, ".") || strings.HasPrefix(branch, "refs/") {
		return errors.New("enter a valid Git branch name")
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", "refs/heads/"+branch); err != nil {
		return errors.New("enter a valid Git branch name")
	}
	return nil
}

func submissionCommitID(sha string) bool {
	return (len(sha) == 40 || len(sha) == 64) && strings.IndexFunc(sha, func(r rune) bool {
		return !(r >= '0' && r <= '9' || r >= 'a' && r <= 'f')
	}) < 0
}

func pushSubmitBackup(ctx context.Context, cwd, sha string, target submitBackupTarget) error {
	if !submissionCommitID(sha) {
		return errors.New("invalid pending submission commit")
	}
	if err := validateSubmitBackupBranch(ctx, cwd, target.Branch); err != nil {
		return err
	}
	if _, err := confirmSubmitRemote(ctx, cwd, target.Remote); err != nil {
		return err
	}
	cmd := exec.CommandContext(ctx, "git", "-c", "remote."+target.Remote.Name+".mirror=false", "push",
		"--porcelain", "--no-follow-tags", "--recurse-submodules=no", "--", target.Remote.Name, sha+":refs/heads/"+target.Branch)
	cmd.Env = append(os.Environ(), "LC_ALL=C")
	result, err := runWorkspaceMutation(ctx, cwd, cmd)
	if err != nil {
		return errors.New("Git could not complete the backup push; check the remote and retry")
	}
	if result.exitCode == 0 {
		return nil
	}
	for _, line := range strings.Split(string(result.stdout), "\n") {
		if strings.HasPrefix(line, "!\t") && (strings.HasSuffix(line, "(non-fast-forward)") || strings.HasSuffix(line, "(fetch first)")) {
			return errors.New("the backup branch has diverged; check the remote branch before retrying")
		}
	}
	return errors.New("Git rejected the backup push; check connectivity, credentials, and branch permissions")
}

func attemptSubmitBackup(ctx context.Context, path, cwd, sha, currentQA string, state *submitBackupState) submitBackupOutcome {
	outcome := submitBackupOutcome{Status: "pushed", Remote: state.Target.Remote.Name, Branch: state.Target.Branch}
	state.Pending = &submitBackupAttempt{SHA: sha}
	err := saveSubmitBackup(path, state)
	if err == nil && currentQA != state.Target.QABranch {
		err = errors.New("the QA branch changed; confirm the backup destination again")
	}
	if err == nil {
		err = pushSubmitBackup(ctx, cwd, sha, state.Target)
	}
	if err == nil {
		state.LastBackedUp = &sha
		state.Pending = nil
		err = saveSubmitBackup(path, state)
	}
	if err != nil {
		outcome.Status, outcome.Error = "failed", err.Error()
		state.Pending = &submitBackupAttempt{SHA: sha, Error: &outcome.Error}
		_ = saveSubmitBackup(path, state)
	}
	return outcome
}

func (b *WorkspaceFileBackend) backupAfterSubmit(ctx context.Context, req landingRequest, sha string) *submitBackupOutcome {
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 2*time.Minute)
	defer cancel()
	unlock, err := b.backups.acquire(ctx, req.projectID)
	if err != nil {
		return &submitBackupOutcome{Status: "failed", Error: "backup could not be started"}
	}
	defer unlock()
	path := b.backupPath(req.projectID)
	state, err := loadSubmitBackup(path)
	if err != nil {
		return &submitBackupOutcome{Status: "failed", Error: err.Error()}
	}
	if state == nil {
		return nil
	}
	qa := ""
	project, current, err := b.submissionBackupProject(req.projectID)
	if err == nil && project.Path == req.projectPath && project.SubmissionsEnabled && current == req.base {
		qa = current
	}
	result := attemptSubmitBackup(ctx, path, req.projectPath, sha, qa, state)
	return &result
}

func (b *WorkspaceFileBackend) submissionBackupProject(id string) (storage.Project, string, error) {
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID == id && !project.Temporary && (b.SubmissionProjectless == nil || !b.SubmissionProjectless.IsProjectlessCatalogPath(project.Path)) {
			qa, err := b.submissionQABranch(project)
			return project, qa, err
		}
	}
	return storage.Project{}, "", errors.New("Merge Submit backup requires a registered project")
}

func (b *WorkspaceFileBackend) mergeSubmitBackup(ctx context.Context, kind string, command json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(command, "type", "projectId", "target")
	if err != nil {
		return nil, err
	}
	var id string
	if json.Unmarshal(fields["projectId"], &id) != nil {
		return nil, errors.New("invalid project ID")
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	if b.Sessions == nil || b.SubmissionDataRoot == "" {
		return nil, errors.New("backup settings are unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	if kind != "inspectMergeSubmitBackup" {
		unlock, err := b.backups.acquire(ctx, id)
		if err != nil {
			return nil, err
		}
		defer unlock()
	}
	project, qa, err := b.submissionBackupProject(id)
	if err != nil {
		return nil, err
	}
	path := b.backupPath(id)
	if kind == "configureMergeSubmitBackup" {
		var target *submitBackupTarget
		if raw, ok := fields["target"]; ok && json.Unmarshal(raw, &target) != nil {
			return nil, errors.New("invalid backup target")
		}
		if err := configureSubmitBackup(ctx, path, project.Path, qa, target); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	state, err := loadSubmitBackup(path)
	if err != nil {
		return nil, err
	}
	if kind == "inspectMergeSubmitBackup" {
		list, err := captureWorkspaceGit(ctx, project.Path, -1, branchMetadataLimit, "remote")
		if err != nil || list.exitCode != 0 || !utf8.Valid(list.stdout) {
			return nil, errors.New("could not inspect Git backup configuration")
		}
		remotes := []submitBackupRemote{}
		for _, name := range strings.Split(strings.TrimSuffix(string(list.stdout), "\n"), "\n") {
			if name == "" {
				continue
			}
			if remote, err := inspectSubmitRemote(ctx, project.Path, strings.TrimSuffix(name, "\r")); err == nil {
				remotes = append(remotes, remote)
			}
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "mergeSubmitBackupProject", "project": map[string]any{"qaBranch": qa, "remotes": remotes, "state": state}}})
	}
	if !project.SubmissionsEnabled {
		return nil, errors.New("Merge Submit is disabled for this project")
	}
	if state == nil || state.Pending == nil {
		return nil, errors.New("there is no pending Merge Submit backup")
	}
	sha := state.Pending.SHA
	if _, err := branchRequired(ctx, project.Path, "check-ref-format", "refs/heads/"+qa); err != nil {
		return nil, errors.New("invalid project QA branch")
	}
	ok, err := workspaceContainsCommit(ctx, project.Path, sha, "refs/heads/"+qa)
	if err != nil || !ok {
		return nil, errors.New("the pending commit is no longer on the QA branch")
	}
	backup := attemptSubmitBackup(ctx, path, project.Path, sha, qa, state)
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "mergeSubmitBackupRetried", "sha": sha, "backup": backup}})
}

func configureSubmitBackup(ctx context.Context, path, cwd, qa string, target *submitBackupTarget) error {
	if target == nil {
		err := os.Remove(path)
		if errors.Is(err, os.ErrNotExist) {
			return nil
		}
		return err
	}
	if target.QABranch != qa {
		return errors.New("the QA branch changed; confirm the backup destination again")
	}
	if err := validateSubmitBackupBranch(ctx, cwd, target.Branch); err != nil {
		return err
	}
	remote, err := confirmSubmitRemote(ctx, cwd, target.Remote)
	if err != nil {
		return err
	}
	target.Remote = remote
	state, err := loadSubmitBackup(path)
	if err != nil {
		return err
	}
	if state != nil && state.Target == *target {
		return nil
	}
	return saveSubmitBackup(path, &submitBackupState{Target: *target})
}
