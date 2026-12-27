package backend

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
	"strings"
)

type workspaceCommitEntry struct {
	SHA        string `json:"sha"`
	ShortSHA   string `json:"short_sha"`
	Subject    string `json:"subject"`
	Body       string `json:"body"`
	Author     string `json:"author"`
	Email      string `json:"author_email"`
	AuthoredAt uint64 `json:"authored_at"`
	gitPanelCount
}

func workspaceHistoryOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "base", "skip", "limit", "scope", "query", "offset", "sha")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	ctx, cancel := branchContext(ctx)
	defer cancel()
	if action == "searchCommits" {
		return searchWorkspaceCommits(ctx, cwd, fields)
	}
	if err := requireHistoryRepository(ctx, cwd); err != nil {
		return nil, err
	}
	if action == "commitEntry" {
		var sha string
		if err := requiredWorkspaceString(fields, "sha", &sha); err != nil {
			return nil, err
		}
		commit, err := resolveHistoryCommit(ctx, cwd, sha)
		if err != nil {
			return nil, err
		}
		if commit == nil {
			return nil, errors.New("unknown commit")
		}
		entry, err := historyCommitEntry(ctx, cwd, *commit)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "commitEntry", "entry": entry})
	}

	skip, err := workspaceHistoryIndex(fields["skip"])
	if err != nil {
		return nil, err
	}
	limit, err := workspaceHistoryIndex(fields["limit"])
	if err != nil {
		return nil, err
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return nil, err
	}
	var revs []string
	switch action {
	case "listCommits":
		if head != nil {
			revs = []string{*head}
		}
	case "listBaseCommits":
		var base *string
		if raw := fields["base"]; raw != nil && json.Unmarshal(raw, &base) != nil {
			return nil, errors.New("invalid commit base branch")
		}
		commit, err := resolveHistoryBase(ctx, cwd, base, head)
		if err != nil {
			return nil, err
		}
		if commit != nil {
			revs = []string{*commit}
		}
	case "listUpstreamCommits":
		upstream, err := resolveHistoryCommit(ctx, cwd, "@{upstream}")
		if err != nil {
			return nil, err
		}
		if upstream != nil {
			revs = []string{*upstream}
			if head != nil {
				revs = append(revs, "--not", *head)
			}
		}
	}
	entries := []workspaceCommitEntry{}
	if len(revs) != 0 && limit != 0 {
		entries, err = historyMetadata(ctx, cwd, revs, skip, limit)
		if err != nil {
			return nil, err
		}
		if err := attachHistoryStats(ctx, cwd, entries); err != nil {
			return nil, err
		}
	}
	return workspaceResult(map[string]any{"type": "commits", "entries": entries})
}

func requireHistoryRepository(ctx context.Context, cwd string) error {
	inside, err := branchRequired(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil {
		return err
	}
	if inside != "true" {
		return errors.New("workspace is not a Git worktree")
	}
	return nil
}

func workspaceHistoryIndex(raw json.RawMessage) (uint64, error) {
	var value *uint64
	if json.Unmarshal(raw, &value) != nil || value == nil {
		return 0, errors.New("invalid commit history pagination")
	}
	return *value, nil
}

func resolveHistoryCommit(ctx context.Context, cwd, ref string) (*string, error) {
	return gitPanelOptional(ctx, cwd, "rev-parse", "--verify", "--quiet", "--end-of-options", ref+"^{commit}")
}

func resolveHistoryBase(ctx context.Context, cwd string, base, head *string) (*string, error) {
	if base != nil {
		return resolveHistoryCommit(ctx, cwd, *base)
	}
	ref, ok := defaultProjectRef(ctx, cwd)
	if ok {
		return resolveHistoryCommit(ctx, cwd, ref)
	}
	if head == nil {
		return nil, nil
	}
	return nil, errors.New("could not resolve default base ref")
}

func historyMetadata(ctx context.Context, cwd string, revs []string, skip, limit uint64) ([]workspaceCommitEntry, error) {
	args := []string{"log", "-z", "--skip=" + strconv.FormatUint(skip, 10), "-n" + strconv.FormatUint(limit, 10),
		"--format=%H%x00%h%x00%an%x00%ae%x00%at%x00%s%x00%b"}
	raw, err := gitPanelRaw(ctx, cwd, append(append(args, revs...), "--")...)
	if err != nil {
		return nil, err
	}
	fields := strings.Split(strings.TrimSuffix(raw, "\x00"), "\x00")
	entries := make([]workspaceCommitEntry, 0, len(fields)/7)
	for i := 0; i+6 < len(fields); i += 7 {
		authoredAt, _ := strconv.ParseUint(fields[i+4], 10, 64)
		entries = append(entries, workspaceCommitEntry{
			SHA: fields[i], ShortSHA: fields[i+1], Author: fields[i+2], Email: fields[i+3],
			AuthoredAt: authoredAt, Subject: fields[i+5], Body: strings.TrimSpace(fields[i+6]),
		})
	}
	return entries, nil
}

func attachHistoryStats(ctx context.Context, cwd string, entries []workspaceCommitEntry) error {
	// Use the SHAs returned by the metadata scan, even if a branch moves.
	// Batching keeps a caller-selected page size from overflowing argv.
	for batch := range slices.Chunk(entries, 512) {
		args := []string{"log", "--no-walk=unsorted", "--format=%x1e%H", "--numstat"}
		for _, entry := range batch {
			args = append(args, entry.SHA)
		}
		raw, err := gitPanelRaw(ctx, cwd, append(args, "--")...)
		if err != nil {
			return err
		}
		counts := make(map[string]gitPanelCount, len(batch))
		for _, record := range strings.Split(raw, "\x1e") {
			sha, lines, _ := strings.Cut(record, "\n")
			if sha = strings.TrimSpace(sha); sha != "" {
				counts[sha] = historyLineCounts(lines)
			}
		}
		for i := range batch {
			batch[i].gitPanelCount = counts[batch[i].SHA]
		}
	}
	return nil
}

func historyLineCounts(output string) gitPanelCount {
	var total gitPanelCount
	for _, line := range strings.Split(output, "\n") {
		parts := strings.SplitN(line, "\t", 3)
		if len(parts) != 3 {
			continue
		}
		added, addErr := strconv.ParseUint(parts[0], 10, 64)
		deleted, delErr := strconv.ParseUint(parts[1], 10, 64)
		if addErr == nil && delErr == nil {
			total.Additions += added
			total.Deletions += deleted
		}
	}
	return total
}

func searchWorkspaceCommits(ctx context.Context, cwd string, fields map[string]json.RawMessage) (json.RawMessage, error) {
	const pageSize, scanSize = 50, 512
	var query string
	if err := requiredWorkspaceString(fields, "query", &query); err != nil {
		return nil, err
	}
	offset, err := workspaceHistoryIndex(fields["offset"])
	if err != nil {
		return nil, err
	}
	scope, err := exactObject(fields["scope"], "type", "branch")
	if err != nil {
		return nil, err
	}
	var kind string
	if err := requiredWorkspaceString(scope, "type", &kind); err != nil {
		return nil, err
	}
	var base *string
	if kind == "base" {
		if raw := scope["branch"]; raw != nil && json.Unmarshal(raw, &base) != nil {
			return nil, errors.New("invalid commit search branch")
		}
	} else if kind != "head" && kind != "allRefs" {
		return nil, errors.New("invalid commit search scope")
	}
	entries := []workspaceCommitEntry{}
	var next *uint64
	query = strings.ToLower(strings.TrimSpace(query))
	if query != "" {
		if err := requireHistoryRepository(ctx, cwd); err != nil {
			return nil, err
		}
		revs, err := workspaceSearchRevs(ctx, cwd, kind, base)
		if err != nil {
			return nil, err
		}
		if len(revs) != 0 {
			entries, next, err = filterWorkspaceHistory(ctx, cwd, revs, query, offset, pageSize, scanSize)
			if err != nil {
				return nil, err
			}
		}
		if err := attachHistoryStats(ctx, cwd, entries); err != nil {
			return nil, err
		}
	}
	return workspaceResult(map[string]any{"type": "commitSearch", "entries": entries, "next_offset": next})
}

func workspaceSearchRevs(ctx context.Context, cwd, kind string, base *string) ([]string, error) {
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return nil, err
	}
	if kind == "allRefs" {
		args := []string{"rev-list", "--no-walk", "--branches", "--remotes", "--tags"}
		if head != nil {
			args = append(args, *head)
		}
		tips, err := branchRequired(ctx, cwd, append(args, "--")...)
		return strings.Fields(tips), err
	}
	if kind == "base" {
		head, err = resolveHistoryBase(ctx, cwd, base, head)
		if err != nil {
			return nil, err
		}
	}
	if head == nil {
		return nil, nil
	}
	return []string{*head}, nil
}

func filterWorkspaceHistory(ctx context.Context, cwd string, revs []string, query string, offset uint64, pageSize, scanSize int) ([]workspaceCommitEntry, *uint64, error) {
	entries := make([]workspaceCommitEntry, 0, pageSize)
	var next uint64
	for {
		batch, err := historyMetadata(ctx, cwd, revs, offset, uint64(scanSize))
		if err != nil {
			return nil, nil, err
		}
		for index, entry := range batch {
			if !historyMatches(entry, query) {
				continue
			}
			if len(entries) == pageSize {
				return entries, &next, nil
			}
			entries = append(entries, entry)
			next = offset + uint64(index) + 1
		}
		if len(batch) < scanSize {
			return entries, nil, nil
		}
		offset += uint64(len(batch))
	}
}

func historyMatches(entry workspaceCommitEntry, query string) bool {
	if len(query) >= 4 && strings.HasPrefix(entry.SHA, query) {
		return true
	}
	for _, field := range []string{entry.Subject, entry.Body, entry.Author, entry.Email} {
		if strings.Contains(strings.ToLower(field), query) {
			return true
		}
	}
	return false
}

func historyCommitEntry(ctx context.Context, cwd, commit string) (workspaceCommitEntry, error) {
	entries, err := historyMetadata(ctx, cwd, []string{commit}, 0, 1)
	if err != nil {
		return workspaceCommitEntry{}, err
	}
	if len(entries) != 1 {
		return workspaceCommitEntry{}, errors.New("unknown commit")
	}
	stat, err := gitPanelRaw(ctx, cwd, "show", "--numstat", "--format=", commit, "--")
	if err != nil {
		return workspaceCommitEntry{}, err
	}
	entries[0].gitPanelCount = historyLineCounts(stat)
	return entries[0], nil
}
