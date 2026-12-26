package backend

import (
	"context"
	"strconv"
	"strings"
)

type gitPanelSnapshot struct {
	Branch     string           `json:"branch"`
	OriginURL  *string          `json:"origin_url"`
	Upstream   *branchUpstream  `json:"upstream"`
	CanPush    bool             `json:"can_push"`
	MergeBase  *string          `json:"merge_base"`
	LandTarget *gitPanelTarget  `json:"land_target"`
	Staged     []gitPanelChange `json:"staged"`
	Unstaged   []gitPanelChange `json:"unstaged"`
}

type gitPanelTarget struct {
	Branch string `json:"branch"`
	Ahead  uint64 `json:"ahead"`
}

type gitPanelCount struct {
	Additions uint64 `json:"additions"`
	Deletions uint64 `json:"deletions"`
}

type gitPanelChange struct {
	Path   string `json:"path"`
	Status string `json:"status"`
	gitPanelCount
	Untracked bool `json:"untracked"`
}

func inspectWorkspaceGitPanel(ctx context.Context, cwd string, base *string) (*gitPanelSnapshot, error) {
	inside, err := gitPanelOptional(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil || inside == nil || *inside != "true" {
		return nil, err
	}

	panel := &gitPanelSnapshot{Branch: "HEAD", Staged: []gitPanelChange{}, Unstaged: []gitPanelChange{}}
	current, err := gitPanelOptional(ctx, cwd, "symbolic-ref", "-q", "HEAD")
	if err != nil {
		return nil, err
	}
	if current != nil {
		panel.Branch = strings.TrimPrefix(*current, "refs/heads/")
	} else if short, ok := branchGit(ctx, cwd, "rev-parse", "--short", "HEAD"); ok {
		panel.Branch = short
	}

	upstream, err := gitPanelOptional(ctx, cwd, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
	if err != nil {
		return nil, err
	}
	if upstream != nil {
		panel.Upstream = &branchUpstream{Name: *upstream}
		if counts, ok := branchGit(ctx, cwd, "rev-list", "--left-right", "--count", "HEAD...@{upstream}", "--"); ok {
			if pair := strings.Fields(counts); len(pair) == 2 {
				panel.Upstream.Ahead, _ = strconv.ParseUint(pair[0], 10, 64)
				panel.Upstream.Behind, _ = strconv.ParseUint(pair[1], 10, 64)
			}
		}
		ahead, _ := gitPanelAhead(ctx, cwd, "@{upstream}")
		panel.CanPush = ahead > 0
	} else {
		remotes, err := branchRequired(ctx, cwd, "remote")
		if err != nil {
			return nil, err
		}
		panel.CanPush = remotes != ""
	}
	origin, result, err := branchGitResult(ctx, cwd, "remote", "get-url", "origin")
	if err != nil {
		return nil, err
	}
	if result.exitCode == 0 && origin != "" {
		panel.OriginURL = &origin
	}

	status, err := gitPanelRaw(ctx, cwd, "status", "--porcelain=v1", "-z", "--untracked-files=all")
	if err != nil {
		return nil, err
	}
	staged, err := gitPanelRaw(ctx, cwd, "diff", "--cached", "--numstat", "-z", "--")
	if err != nil {
		return nil, err
	}
	unstaged, err := gitPanelRaw(ctx, cwd, "diff", "--numstat", "-z", "--")
	if err != nil {
		return nil, err
	}
	panel.readChanges(status, gitPanelNumstat(staged), gitPanelNumstat(unstaged))

	land, err := checkoutLandBase(ctx, cwd, current, base)
	if err != nil {
		return nil, err
	}
	if land != "" {
		ref := "refs/heads/" + land
		if mergeBase, ok := branchGit(ctx, cwd, "merge-base", "HEAD", ref); ok && mergeBase != "" {
			panel.MergeBase = &mergeBase
		}
		ahead, err := gitPanelAhead(ctx, cwd, ref)
		if err != nil {
			return nil, err
		}
		if ahead > 0 {
			panel.LandTarget = &gitPanelTarget{Branch: land, Ahead: ahead}
		}
	}
	return panel, nil
}

// Porcelain starts with a space when the first path is only unstaged.
func gitPanelRaw(ctx context.Context, cwd string, args ...string) (string, error) {
	result, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, args...)
	if err != nil {
		return "", err
	}
	if result.exitCode != 0 {
		return "", branchGitFailure(result)
	}
	return strings.ToValidUTF8(string(result.stdout), "�"), nil
}

func gitPanelOptional(ctx context.Context, cwd string, args ...string) (*string, error) {
	out, result, err := branchGitResult(ctx, cwd, args...)
	if err != nil {
		return nil, err
	}
	switch result.exitCode {
	case 0:
		return &out, nil
	case 1, 128:
		return nil, nil
	default:
		return nil, branchGitFailure(result)
	}
}

func gitPanelAhead(ctx context.Context, cwd, ref string) (uint64, error) {
	count, err := gitPanelOptional(ctx, cwd, "rev-list", "--count", ref+"..HEAD", "--")
	if err != nil || count == nil {
		return 0, err
	}
	value, _ := strconv.ParseUint(*count, 10, 64)
	return value, nil
}

func (panel *gitPanelSnapshot) readChanges(status string, staged, unstaged map[string]gitPanelCount) {
	fields := strings.Split(status, "\x00")
	for i := 0; i < len(fields); i++ {
		field := fields[i]
		if len(field) < 4 {
			continue
		}
		x, y, path := field[0], field[1], field[3:]
		if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
			i++ // Porcelain -z puts the rename destination first, then the source.
		}
		if x != ' ' && x != '?' {
			panel.Staged = append(panel.Staged, gitPanelChange{Path: path, Status: string(x), gitPanelCount: staged[path]})
		}
		if x == '?' {
			panel.Unstaged = append(panel.Unstaged, gitPanelChange{Path: path, Status: "??", Untracked: true})
		} else if y != ' ' {
			panel.Unstaged = append(panel.Unstaged, gitPanelChange{Path: path, Status: string(y), gitPanelCount: unstaged[path]})
		}
	}
}

func gitPanelNumstat(output string) map[string]gitPanelCount {
	counts := make(map[string]gitPanelCount)
	fields := strings.Split(output, "\x00")
	for i := 0; i < len(fields); i++ {
		parts := strings.SplitN(fields[i], "\t", 3)
		if len(parts) != 3 {
			continue
		}
		path := parts[2]
		if path == "" {
			if i+2 >= len(fields) {
				break
			}
			// Numstat -z puts the rename source first, then the destination.
			i += 2
			path = fields[i]
		}
		added, _ := strconv.ParseUint(parts[0], 10, 64)
		deleted, _ := strconv.ParseUint(parts[1], 10, 64)
		counts[path] = gitPanelCount{added, deleted}
	}
	return counts
}
