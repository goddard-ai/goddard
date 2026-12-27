package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

type checkoutStatus struct {
	UncommittedChanges bool   `json:"uncommitted_changes"`
	UnpushedCommits    uint64 `json:"unpushed_commits"`
}

func workspaceCheckoutOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "base", "path", "git_ref", "eligibility_only")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	ctx, cancel := branchContext(ctx)
	defer cancel()

	if action == "inspectCommit" {
		return inspectCommit(ctx, cwd)
	}
	if action == "inspectArchivePreview" || action == "inspectCheckoutStatus" || action == "inspectGitPanel" {
		var base *string
		if value := fields["base"]; value != nil && json.Unmarshal(value, &base) != nil {
			return nil, errors.New("invalid workspace base branch")
		}
		if action == "inspectArchivePreview" {
			var eligibility bool
			if raw := fields["eligibility_only"]; raw != nil && (string(raw) == "null" || json.Unmarshal(raw, &eligibility) != nil) {
				return nil, errors.New("invalid eligibility flag")
			}
			return archivePreview(ctx, cwd, base, eligibility)
		}
		if action == "inspectGitPanel" {
			snapshot, err := inspectWorkspaceGitPanel(ctx, cwd, base)
			if err != nil {
				return nil, err
			}
			return workspaceResult(map[string]any{"type": "gitPanel", "snapshot": snapshot})
		}
		status, err := readCheckoutStatus(ctx, cwd, base)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "checkoutStatus", "status": status})
	}
	var path string
	if err := requiredWorkspaceString(fields, "path", &path); err != nil {
		return nil, err
	}
	if action == "resolveRemoteFile" {
		file, err := resolveRemoteFile(ctx, cwd, path)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "remoteFile", "file": file})
	}
	if path == "" {
		return nil, errors.New("workspace path must not be empty")
	}
	if action == "readFileAtRef" {
		var ref string
		if err := requiredWorkspaceString(fields, "git_ref", &ref); err != nil {
			return nil, err
		}
		// Explicit blob mode and the option terminator preserve the literal
		// ref:path operand and prevent falling back to filesystem content.
		result, err := captureWorkspaceGit(ctx, cwd, -1, int(maxWorkspaceBinaryBytes), "cat-file", "blob", "--", ref+":"+path)
		if err != nil {
			return nil, err
		}
		if result.exitCode != 0 {
			return nil, branchGitFailure(result)
		}
		if !utf8.Valid(result.stdout) {
			return nil, errors.New("Git file is not UTF-8 text")
		}
		return workspaceResult(map[string]any{"type": "textFile", "content": string(result.stdout)})
	}
	switch action {
	case "discardFile":
		err = discardWorkspaceFile(ctx, cwd, path)
	case "ignoreFile":
		err = ignoreWorkspaceFile(ctx, cwd, path)
	case "stageFile", "unstageFile":
		err = updateWorkspaceIndex(ctx, cwd, path, action == "stageFile")
	default:
		return nil, errors.New("invalid checkout operation")
	}
	if err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func updateWorkspaceIndex(ctx context.Context, cwd, path string, stage bool) error {
	args := []string{"add"}
	if stage {
		_, tracked, err := branchGitResult(ctx, cwd, "--literal-pathspecs", "ls-files", "--error-unmatch", "--", path)
		if err != nil {
			return err
		}
		switch tracked.exitCode {
		case 0:
			args = append(args, "-u")
		case 1:
		default:
			return branchGitFailure(tracked)
		}
	} else {
		head, err := branchOptional(ctx, cwd, "rev-parse", "--verify", "--quiet", "HEAD")
		if err != nil {
			return err
		}
		args = []string{"rm", "-q", "--cached"}
		if head != nil {
			args = []string{"reset", "-q", "HEAD"}
		}
	}
	result, err := mutateWorkspaceGit(ctx, cwd, append(append([]string{"--literal-pathspecs"}, args...), "--", path)...)
	if err != nil {
		return err
	}
	if result.exitCode != 0 {
		return branchGitFailure(result)
	}
	return nil
}

func readCheckoutStatus(ctx context.Context, cwd string, base *string) (*checkoutStatus, error) {
	info, err := os.Stat(cwd)
	if errors.Is(err, os.ErrNotExist) || (err == nil && !info.IsDir()) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	inside, result, err := branchGitResult(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil {
		return nil, err
	}
	if result.exitCode != 0 {
		if result.exitCode == 128 && strings.HasPrefix(string(result.stderr), "fatal: not a git repository (or any") {
			absolute, err := filepath.Abs(cwd)
			if err != nil {
				return nil, err
			}
			for dir := absolute; ; dir = filepath.Dir(dir) {
				if _, err := os.Lstat(filepath.Join(dir, ".git")); !errors.Is(err, os.ErrNotExist) {
					return nil, branchGitFailure(result)
				}
				if filepath.Dir(dir) == dir {
					return nil, nil
				}
			}
		}
		return nil, branchGitFailure(result)
	}
	if inside != "true" {
		return nil, nil
	}
	dirty, err := branchRequired(ctx, cwd, "status", "--porcelain=v1", "--untracked-files=normal")
	if err != nil {
		return nil, err
	}
	subjects, err := checkoutOnlySubjects(ctx, cwd, base)
	if err != nil {
		return nil, err
	}
	return &checkoutStatus{UncommittedChanges: dirty != "", UnpushedCommits: uint64(len(subjects))}, nil
}

func checkoutOnlySubjects(ctx context.Context, cwd string, base *string) ([]string, error) {
	remotes, err := branchRequired(ctx, cwd, "remote")
	if err != nil || remotes == "" {
		return []string{}, err
	}
	head, err := branchOptional(ctx, cwd, "rev-parse", "--verify", "--quiet", "HEAD")
	if err != nil || head == nil {
		return []string{}, err
	}
	current, err := branchOptional(ctx, cwd, "symbolic-ref", "-q", "HEAD")
	if err != nil {
		return []string{}, err
	}
	args := []string{"log", "--format=%H%x00%s", *head, "--not"}
	if current != nil {
		if name, ok := strings.CutPrefix(*current, "refs/heads/"); ok {
			args = append(args, "--exclude="+name)
		}
	}
	log, err := branchRequired(ctx, cwd, append(args, "--branches", "--tags", "--remotes", "--")...)
	if err != nil {
		return []string{}, err
	}
	type commit struct{ sha, subject string }
	var commits []commit
	for _, line := range strings.Split(log, "\n") {
		if sha, subject, ok := strings.Cut(line, "\x00"); ok && strings.TrimSpace(subject) != "" {
			commits = append(commits, commit{sha, subject})
		}
	}
	if len(commits) == 0 {
		return []string{}, nil
	}
	land, err := checkoutLandBase(ctx, cwd, current, base)
	if err != nil {
		return []string{}, err
	}
	landed := map[string]bool{}
	if land != "" {
		log, err := branchRequired(ctx, cwd, "cherry", "refs/heads/"+land, *head)
		if err != nil {
			return []string{}, err
		}
		for _, line := range strings.Split(log, "\n") {
			if sha, ok := strings.CutPrefix(line, "- "); ok {
				landed[sha] = true
			}
		}
	}
	subjects := make([]string, 0, len(commits))
	for _, entry := range commits {
		if !landed[entry.sha] {
			subjects = append(subjects, entry.subject)
		}
	}
	return subjects, nil
}

func checkoutLandBase(ctx context.Context, cwd string, current, recorded *string) (string, error) {
	usable := func(name string) (string, error) {
		if name == "" {
			return "", nil
		}
		ref := "refs/heads/" + name
		if current != nil && *current == ref {
			return "", nil
		}
		found, err := branchOptional(ctx, cwd, "show-ref", "--verify", "--quiet", ref)
		if err != nil || found == nil {
			return "", err
		}
		return name, nil
	}
	if recorded != nil {
		if value, err := usable(*recorded); value != "" || err != nil {
			return value, err
		}
	}
	remote, err := branchOptional(ctx, cwd, "symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD")
	if err != nil {
		return "", err
	}
	if remote != nil {
		if name, ok := strings.CutPrefix(*remote, "origin/"); ok {
			if value, err := usable(name); value != "" || err != nil {
				return value, err
			}
		}
	}
	worktrees, err := listRepoWorktrees(ctx, cwd, true)
	if err != nil {
		return "", err
	}
	if worktrees != nil && len(*worktrees) > 0 && (*worktrees)[0].Branch != nil {
		if value, err := usable(*(*worktrees)[0].Branch); value != "" || err != nil {
			return value, err
		}
	}
	for _, name := range []string{"main", "master"} {
		if value, err := usable(name); value != "" || err != nil {
			return value, err
		}
	}
	return "", nil
}

func inspectCommit(ctx context.Context, cwd string) (json.RawMessage, error) {
	if err := requireHistoryRepository(ctx, cwd); err != nil {
		return nil, err
	}
	branch, err := branchRequired(ctx, cwd, "branch", "--show-current")
	if err != nil {
		return nil, err
	}
	if branch == "" {
		branch, _ = branchGit(ctx, cwd, "rev-parse", "--short", "HEAD")
		if branch == "" {
			branch = "HEAD"
		}
	}
	status, err := gitPanelRaw(ctx, cwd, "status", "--porcelain=v1", "--untracked-files=all")
	if err != nil {
		return nil, err
	}
	staged, unstaged := false, false
	for _, line := range strings.Split(status, "\n") {
		if len(line) < 2 {
			continue
		}
		staged = staged || line[0] != ' ' && line[0] != '?'
		unstaged = unstaged || line[1] != ' ' || line[0] == '?'
	}
	cached, _ := branchGit(ctx, cwd, "diff", "--cached", "--numstat", "--")
	index := historyLineCounts(cached)
	all, ok := branchGit(ctx, cwd, "diff", "--numstat", "HEAD", "--")
	total := historyLineCounts(all)
	if !ok {
		working, _ := branchGit(ctx, cwd, "diff", "--numstat", "--")
		total = historyLineCounts(working)
		total.Additions += index.Additions
		total.Deletions += index.Deletions
	}
	upstream, err := gitPanelOptional(ctx, cwd, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
	if err != nil {
		return nil, err
	}
	canPush := false
	if upstream == nil {
		remotes, err := branchRequired(ctx, cwd, "remote")
		if err != nil {
			return nil, err
		}
		canPush = remotes != ""
	} else {
		ahead, _ := gitPanelAhead(ctx, cwd, *upstream)
		canPush = ahead > 0
	}
	return workspaceResult(map[string]any{"type": "commitSnapshot", "snapshot": map[string]any{
		"branch": branch, "additions": total.Additions, "deletions": total.Deletions,
		"staged_additions": index.Additions, "staged_deletions": index.Deletions,
		"has_staged": staged, "has_unstaged": unstaged, "can_push": canPush,
	}})
}

func archivePreview(ctx context.Context, cwd string, base *string, eligibility bool) (json.RawMessage, error) {
	files := []map[string]string{}
	subjects := []string{}
	result := func() (json.RawMessage, error) {
		return workspaceResult(map[string]any{"type": "archivePreview", "preview": map[string]any{"files": files, "unpushed_commits": subjects}})
	}
	if _, err := os.Stat(cwd); os.IsNotExist(err) {
		return result()
	} else if err != nil {
		return nil, err
	}
	inside, err := gitPanelOptional(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil {
		return nil, err
	}
	if inside == nil || *inside != "true" {
		return workspaceResult(map[string]any{"type": "archivePreview", "preview": nil})
	}
	flag := "--untracked-files=all"
	if eligibility {
		flag = "--untracked-files=normal"
	}
	raw, err := gitPanelRaw(ctx, cwd, "status", "--porcelain=v1", flag)
	if err != nil {
		return nil, err
	}
	for line := range strings.SplitSeq(strings.TrimRight(raw, " \r\n\t"), "\n") {
		if len(line) < 3 {
			continue
		}
		files = append(files, map[string]string{"status": strings.TrimSpace(line[:3]), "path": line[3:]})
		if eligibility {
			return result()
		}
	}
	subjects, err = checkoutOnlySubjects(ctx, cwd, base)
	if err != nil {
		return nil, err
	}
	return result()
}

func resolveRemoteFile(ctx context.Context, cwd, path string) (map[string]string, error) {
	listed, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, "ls-files", "--full-name", "-z", "--error-unmatch", "--", ":(literal)"+path)
	if err != nil || listed.exitCode != 0 {
		return nil, err
	}
	name, _, _ := strings.Cut(strings.ToValidUTF8(string(listed.stdout), "�"), "\x00")
	if name == "" {
		return nil, nil
	}
	upstream, _ := branchGit(ctx, cwd, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
	reference, tracked := strings.CutPrefix(upstream, "origin/")
	if !tracked {
		reference, _ = branchGit(ctx, cwd, "branch", "--show-current")
	}
	ref := "refs/remotes/origin/" + reference
	if reference == "" {
		// A detached commit is linkable only when a branch on origin contains it.
		contained, ok := branchGit(ctx, cwd, "for-each-ref", "--count=1", "--contains", "HEAD", "refs/remotes/origin")
		if !ok || contained == "" {
			return nil, ctx.Err()
		}
		ref, ok = branchGit(ctx, cwd, "rev-parse", "HEAD")
		if !ok {
			return nil, ctx.Err()
		}
		reference = ref
	}
	kind, result, err := branchGitResult(ctx, cwd, "cat-file", "-t", ref+":"+name)
	if err != nil || result.exitCode != 0 || kind != "blob" {
		return nil, err
	}
	return map[string]string{"reference": reference, "path": name}, nil
}
