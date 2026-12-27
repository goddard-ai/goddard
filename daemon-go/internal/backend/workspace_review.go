package backend

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const reviewNotes = "refs/notes/qa"
const reviewLimit = 200

type reviewRecord struct {
	Reviewer string `json:"reviewer"`
	Decision string `json:"decision"`
	At       uint64 `json:"at"`
}

type reviewEntry struct {
	Commit   workspaceCommitEntry `json:"commit"`
	Plans    []string             `json:"testPlans"`
	Needs    bool                 `json:"needsReview"`
	Reviews  []reviewRecord       `json:"reviews"`
	Rejected bool                 `json:"rejected"`
	Reverted bool                 `json:"reverted"`
	Approved bool                 `json:"approved"`
}

type reviewQueue struct {
	Base      string        `json:"baseBranch"`
	BaseSHA   *string       `json:"baseSha"`
	Branch    string        `json:"reviewBranch"`
	Entries   []reviewEntry `json:"entries"`
	Frontier  *string       `json:"frontier"`
	Truncated bool          `json:"truncated"`
}

func (b *WorkspaceFileBackend) reviewBranch(ctx context.Context, cwd, common string) (string, error) {
	var project storage.Project
	if b.Sessions != nil {
		projects, _ := b.Sessions.CatalogSnapshot()
		path := canonicalBranchPath(cwd)
		for _, p := range projects {
			root := canonicalBranchPath(p.Path)
			if path == root || strings.HasPrefix(path, root+string(os.PathSeparator)) {
				project = p
				break
			}
		}
		if project.Path == "" {
			for _, p := range projects {
				if dir, err := gitCommonDir(ctx, p.Path); err == nil && dir != nil && *dir == common {
					project = p
					break
				}
			}
		}
	}
	name := "dev"
	if b.ReadSubmissionSettings != nil {
		var err error
		name, err = b.submissionQABranch(project)
		if err != nil {
			return "", err
		}
	} else if project.QABranch != nil && strings.TrimSpace(*project.QABranch) != "" {
		name = strings.TrimSpace(*project.QABranch)
	}
	return checkedQABranch(ctx, cwd, name)
}

func checkedQABranch(ctx context.Context, cwd, name string) (string, error) {
	if strings.HasPrefix(name, "-") || strings.ContainsAny(name, " \t\r\n:~^?*[\\") || strings.Contains(name, "..") {
		return "", fmt.Errorf("%q is not a usable branch name — fix the QA branch setting", name)
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", "refs/heads/"+name); err != nil {
		return "", err
	}
	return name, nil
}

func (b *WorkspaceFileBackend) workspaceReview(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	keys := []string{"type", "cwd"}
	decision := action == "reviewApprove" || action == "reviewReject"
	if decision {
		keys = append(keys, "sha")
	}
	fields, err := exactObject(raw, keys...)
	var cwd, sha string
	if err != nil || requiredWorkspaceString(fields, "cwd", &cwd) != nil || cwd == "" {
		return nil, errors.New("invalid review request")
	}
	if decision {
		if requiredWorkspaceString(fields, "sha", &sha) != nil || len(sha) != 40 {
			return nil, errors.New("invalid review commit")
		}
		if _, err := hex.DecodeString(sha); err != nil {
			return nil, errors.New("invalid review commit")
		}
	}
	dir, err := gitCommonDir(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if dir == nil {
		if action == "reviewQueue" {
			return workspaceResult(map[string]any{"type": "reviewQueue", "queue": nil})
		}
		return nil, errors.New("not inside a repository")
	}
	branch, err := b.reviewBranch(ctx, cwd, *dir)
	if err != nil {
		return nil, err
	}
	release, err := b.integrations.acquire(ctx, *dir)
	if err != nil {
		return nil, err
	}
	defer release()
	if !decision {
		_ = syncGit(ctx, cwd, "fetch", "origin")
	}
	fetchReviewNotes(ctx, cwd)
	if decision {
		verdict := "approved"
		if action == "reviewReject" {
			verdict = "rejected"
		}
		if err := recordReview(ctx, cwd, "refs/remotes/origin/"+branch, sha, verdict); err != nil {
			return nil, err
		}
		if action == "reviewReject" {
			if err := revertReview(ctx, cwd, branch, sha); err != nil {
				return nil, err
			}
		}
	}
	queue, err := loadReviewQueue(ctx, cwd, branch)
	if err != nil {
		return nil, err
	}
	if action == "reviewPromote" {
		if queue.Frontier == nil {
			return nil, fmt.Errorf("nothing on %s is approved for promotion", branch)
		}
		if err := syncGit(ctx, cwd, "push", "origin", *queue.Frontier+":refs/heads/"+queue.Base); err != nil {
			return nil, err
		}
		queue, err = loadReviewQueue(ctx, cwd, branch)
		if err != nil {
			return nil, err
		}
	}
	if action != "reviewQueue" {
		if origin, ok := branchGit(ctx, cwd, "remote", "get-url", "origin"); ok {
			if b.NotifyReview != nil {
				b.NotifyReview(origin, decision)
			}
			if b.NotifyPush != nil {
				if action == "reviewReject" {
					b.NotifyPush(origin, []string{branch})
				}
				if action == "reviewPromote" {
					b.NotifyPush(origin, []string{queue.Base})
				}
			}
		}
	}
	return workspaceResult(map[string]any{"type": "reviewQueue", "queue": queue})
}

func fetchReviewNotes(ctx context.Context, cwd string) {
	_ = syncGit(ctx, cwd, "fetch", "origin", "+"+reviewNotes+":"+reviewNotes)
}

func loadReviewQueue(ctx context.Context, cwd, branch string) (reviewQueue, error) {
	q := reviewQueue{Base: "main", Branch: branch, Entries: []reviewEntry{}}
	base, err := FriendDefaultBranch(ctx, cwd)
	if err != nil {
		return q, err
	}
	if base != nil {
		q.Base = *base
	}
	remote, err := resolveHistoryCommit(ctx, cwd, "refs/remotes/origin/"+branch)
	if err != nil || remote == nil {
		return q, err
	}
	q.BaseSHA, err = resolveHistoryCommit(ctx, cwd, "refs/remotes/origin/"+q.Base)
	if err != nil {
		return q, err
	}
	span := *remote
	promote := false
	if q.BaseSHA != nil {
		span = *q.BaseSHA + ".." + span
		promote, err = workspaceContainsCommit(ctx, cwd, *q.BaseSHA, *remote)
		if err != nil {
			return q, err
		}
	}
	commits, err := historyMetadata(ctx, cwd, []string{span}, 0, reviewLimit+1)
	if err != nil {
		return q, err
	}
	if len(commits) > reviewLimit {
		q.Truncated = true
		commits = commits[:reviewLimit]
		promote = false
	}
	if err := attachHistoryStats(ctx, cwd, commits); err != nil {
		return q, err
	}
	notes, err := gitPanelRaw(ctx, cwd, "log", "-n200", "--notes=qa", "--format=%H%x1f%N%x1e", span, "--")
	if err != nil {
		return q, err
	}
	byCommit := map[string][]reviewRecord{}
	for _, r := range strings.Split(notes, "\x1e") {
		sha, body, ok := strings.Cut(r, "\x1f")
		if ok {
			byCommit[strings.TrimSpace(sha)] = latestReviews(body)
		}
	}
	paths, err := gitPanelRaw(ctx, cwd, "log", "-n200", "--format=%x1e%H", "--name-only", span, "--")
	if err != nil {
		return q, err
	}
	sensitive := map[string]bool{}
	for _, record := range strings.Split(paths, "\x1e") {
		sha, body, _ := strings.Cut(record, "\n")
		for _, path := range strings.Split(body, "\n") {
			if sensitiveReviewPath(strings.TrimSpace(path)) {
				sensitive[strings.TrimSpace(sha)] = true
				break
			}
		}
	}
	reverted := map[string]bool{}
	for _, c := range commits {
		for _, line := range strings.Split(c.Body, "\n") {
			if sha, ok := strings.CutPrefix(strings.TrimSpace(line), "This reverts commit "); ok {
				sha = strings.TrimRight(sha, ".")
				if len(sha) == 40 {
					reverted[sha] = true
				}
			}
		}
	}
	slices.Reverse(commits)
	for _, c := range commits {
		entry := reviewEntry{Commit: c, Plans: []string{}, Reviews: append([]reviewRecord{}, byCommit[c.SHA]...), Reverted: reverted[c.SHA]}
		for _, line := range strings.Split(c.Body, "\n") {
			k, v, _ := strings.Cut(line, ":")
			if strings.EqualFold(strings.TrimSpace(k), "test-plan") && strings.TrimSpace(v) != "" {
				entry.Plans = append(entry.Plans, strings.TrimSpace(v))
			}
		}
		entry.Needs = sensitive[c.SHA] || len(entry.Plans) > 0
		entry.Approved = !entry.Needs
		for _, r := range entry.Reviews {
			if r.Decision == "rejected" {
				entry.Rejected = true
			} else {
				entry.Approved = true
			}
		}
		entry.Approved = entry.Approved && !entry.Rejected
		promote = promote && (entry.Approved || entry.Reverted)
		if promote {
			q.Frontier = &c.SHA
		}
		q.Entries = append(q.Entries, entry)
	}
	return q, nil
}

func latestReviews(body string) []reviewRecord {
	byName := map[string]reviewRecord{}
	for _, line := range strings.Split(body, "\n") {
		var item struct {
			Version  *uint8  `json:"v"`
			Reviewer *string `json:"reviewer"`
			Decision string  `json:"decision"`
			At       *uint64 `json:"at"`
		}
		if json.Unmarshal([]byte(line), &item) != nil || item.Version == nil || item.Reviewer == nil || item.At == nil || (item.Decision != "approved" && item.Decision != "rejected") {
			continue
		}
		if *item.At >= byName[*item.Reviewer].At {
			byName[*item.Reviewer] = reviewRecord{*item.Reviewer, item.Decision, *item.At}
		}
	}
	records := []reviewRecord{}
	for _, name := range slices.Sorted(maps.Keys(byName)) {
		records = append(records, byName[name])
	}
	return records
}

func sensitiveReviewPath(path string) bool {
	lower := strings.ToLower(path)
	name := filepath.Base(lower)
	switch name {
	case "cargo.toml", "cargo.lock", "package.json", "package-lock.json", "bun.lock", "bun.lockb", "pnpm-lock.yaml", "yarn.lock":
		return true
	}
	return strings.HasPrefix(lower, ".github/") || strings.HasPrefix(name, ".env") || strings.Contains(name, "secret") || strings.Contains(name, "credential")
}

func recordReview(ctx context.Context, cwd, source, sha, decision string) error {
	if ok, err := workspaceContainsCommit(ctx, cwd, sha, source); err != nil || !ok {
		return fmt.Errorf("%s is not on %s — it may have been promoted or reverted already", sha, source)
	}
	name, _ := branchGit(ctx, cwd, "config", "user.name")
	email, _ := branchGit(ctx, cwd, "config", "user.email")
	if name == "" {
		name = email
	} else if email != "" {
		name += " <" + email + ">"
	}
	if name == "" {
		return errors.New("set git user.name and user.email to record reviews")
	}
	line, err := json.Marshal(struct {
		V int `json:"v"`
		reviewRecord
	}{1, reviewRecord{name, decision, uint64(time.Now().Unix())}})
	if err != nil {
		return err
	}
	existing, _ := branchGit(ctx, cwd, "notes", "--ref", "qa", "show", sha)
	content := string(line)
	if existing != "" {
		content = existing + "\n" + content
	}
	if err := syncGit(ctx, cwd, "notes", "--ref", "qa", "add", "-f", "-m", content, sha); err != nil {
		return err
	}
	for range 3 {
		if err := syncGit(ctx, cwd, "push", "origin", reviewNotes+":"+reviewNotes); err == nil {
			return nil
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		remote := "refs/notes/qa-remote-" + id
		if err := syncGit(ctx, cwd, "fetch", "origin", reviewNotes+":"+remote); err != nil {
			return err
		}
		err = syncGit(ctx, cwd, "notes", "--ref", "qa", "merge", "-s", "cat_sort_uniq", remote)
		_ = syncGit(ctx, cwd, "update-ref", "-d", remote)
		if err != nil {
			return err
		}
	}
	return errors.New("pushing refs/notes/qa kept losing the race")
}

func revertReview(ctx context.Context, cwd, branch, sha string) error {
	var last error
	for range 2 {
		_ = syncGit(ctx, cwd, "fetch", "origin", branch)
		path, err := os.MkdirTemp("", "goddard-qa-")
		if err != nil {
			return err
		}
		if err = syncGit(ctx, cwd, "worktree", "add", "--detach", path, "refs/remotes/origin/"+branch); err != nil {
			_ = os.Remove(path)
			return err
		}
		last = syncGit(ctx, path, "revert", "--no-edit", sha)
		if last != nil {
			files, _ := branchGit(ctx, path, "diff", "--name-only", "--diff-filter=U")
			if files != "" {
				last = fmt.Errorf("reverting %.12s on %s conflicts in %s", sha, branch, strings.ReplaceAll(files, "\n", ", "))
			}
			_ = syncGit(ctx, path, "revert", "--abort")
		} else {
			last = syncGit(ctx, path, "push", "origin", "HEAD:refs/heads/"+branch)
		}
		if err := syncGit(context.WithoutCancel(ctx), cwd, "worktree", "remove", "--force", "--", path); err != nil {
			return errors.Join(last, err)
		}
		if last == nil {
			return nil
		}
	}
	return last
}

func (b *WorkspaceFileBackend) FetchReviewNotes(ctx context.Context, cwd, origin string) {
	dir, err := gitCommonDir(ctx, cwd)
	if err != nil || dir == nil {
		return
	}
	release, err := b.integrations.acquire(ctx, *dir)
	if err != nil {
		return
	}
	defer release()
	if verifySyncRepo(ctx, friends.Checkout{Repo: cwd, Origin: origin}) == nil {
		fetchReviewNotes(ctx, cwd)
	}
}
