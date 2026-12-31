package backend

import (
	"bytes"
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type taskHandoff struct {
	SessionID            string  `json:"sessionId"`
	ProjectID            string  `json:"projectId"`
	ProjectName          string  `json:"projectName"`
	JobTitle             string  `json:"jobTitle"`
	Outcome              *string `json:"outcome"`
	StoppedAt            uint64  `json:"stoppedAt"`
	WorkspaceUnavailable bool    `json:"workspaceUnavailable"`
}

type handoffEmployee struct {
	SessionID, State, JobTitle string
	Expired                    bool
	ExpiredAt                  *uint64
	CreatedAt                  uint64
	Assignment                 *struct{ OutcomeID string }
}

type handoffDeliverable struct {
	Path       string
	Directory  bool
	SourcePath *string
}

type handoffCandidate struct {
	taskHandoff
	project, path, qa string
	base              *string
}

func (b *BossViewBackend) handoffCandidates(ctx context.Context, qa string) ([]handoffCandidate, []handoffDeliverable, error) {
	raw, err := b.Snapshot(ctx)
	if err != nil {
		return nil, nil, err
	}
	var doc struct {
		Employees, RetiredEmployees []handoffEmployee
		Outcomes                    []struct{ ID, Outcome string }
		Deliverables                []handoffDeliverable
	}
	if len(raw) > 0 {
		if err = json.Unmarshal(raw, &doc); err != nil {
			return nil, nil, err
		}
	}
	projects, sessions := b.HandoffSessions.CatalogSnapshot()
	byProject := map[string]storage.Project{}
	for _, p := range projects {
		byProject[p.ID] = p
	}
	tasks := map[string]map[string]json.RawMessage{}
	for _, s := range sessions {
		var id string
		if err = json.Unmarshal(s.Projection["id"], &id); err != nil {
			return nil, nil, err
		}
		tasks[id] = s.Projection
	}
	outcomes := map[string]*string{}
	for _, o := range doc.Outcomes {
		outcomes[o.ID] = &o.Outcome
	}
	var candidates []handoffCandidate
	for _, e := range append(doc.Employees, doc.RetiredEmployees...) {
		if !e.Expired && e.State != "expired" {
			continue
		}
		task := tasks[e.SessionID]
		var ws struct {
			Kind, Path            string
			BaseBranch, AdoptedBy *string
			Borrowed              bool
		}
		if json.Unmarshal(task["workspace"], &ws) != nil || ws.Kind != "worktree" || ws.Borrowed || ws.AdoptedBy != nil {
			continue
		}
		var project string
		if json.Unmarshal(task["project_id"], &project) != nil {
			continue
		}
		p, ok := byProject[project]
		if !ok {
			continue
		}
		c := handoffCandidate{taskHandoff: taskHandoff{SessionID: e.SessionID, ProjectID: p.ID, ProjectName: p.Name, JobTitle: e.JobTitle, StoppedAt: e.CreatedAt}, path: ws.Path, base: ws.BaseBranch, project: p.Path, qa: qa}
		if e.ExpiredAt != nil {
			c.StoppedAt = *e.ExpiredAt
		}
		if e.Assignment != nil {
			c.Outcome = outcomes[e.Assignment.OutcomeID]
		}
		if e.JobTitle == "" {
			_ = json.Unmarshal(task["title"], &c.JobTitle)
		}
		if p.QABranch != nil && strings.TrimSpace(*p.QABranch) != "" {
			c.qa = strings.TrimSpace(*p.QABranch)
		}
		candidates = append(candidates, c)
	}
	return candidates, doc.Deliverables, nil
}

func (b *BossViewBackend) taskHandoffs(ctx context.Context, agent string, op json.RawMessage) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("only a human can inspect task handoffs")
	}
	if _, err := bossOperationFields(op, "type"); err != nil {
		return nil, err
	}
	if b.Enabled == nil || !b.Enabled(ctx) || b.HandoffSessions == nil || b.Snapshot == nil {
		return nil, errors.New("Boss task handoffs are unavailable")
	}
	settings, err := b.activateEnabled(ctx)
	if err != nil {
		return nil, err
	}
	qa := cmp.Or(strings.TrimSpace(settings.QA), "dev")
	candidates, files, err := b.handoffCandidates(ctx, qa)
	if err != nil {
		return nil, err
	}
	var pending []handoffCandidate
	for _, c := range candidates {
		found, err := c.pending(ctx, files)
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if err != nil {
			c.WorkspaceUnavailable = true
		}
		if found || err != nil {
			pending = append(pending, c)
		}
	}
	// Git and file reads can outlive the original assignment. Recheck both
	// the stopped assignment and the unborrowed checkout after those reads.
	latest, _, err := b.handoffCandidates(ctx, qa)
	if err != nil {
		return nil, err
	}
	owned := map[string]handoffCandidate{}
	for _, c := range latest {
		owned[c.SessionID] = c
	}
	rows := make([]taskHandoff, 0, len(pending))
	for _, c := range pending {
		if now, ok := owned[c.SessionID]; ok && now.StoppedAt == c.StoppedAt && now.path == c.path && now.ProjectID == c.ProjectID {
			rows = append(rows, c.taskHandoff)
		}
	}
	slices.SortFunc(rows, func(a, b taskHandoff) int {
		if a.WorkspaceUnavailable != b.WorkspaceUnavailable {
			if a.WorkspaceUnavailable {
				return 1
			}
			return -1
		}
		return cmp.Or(cmp.Compare(b.StoppedAt, a.StoppedAt), cmp.Compare(a.SessionID, b.SessionID))
	})
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": map[string]any{"type": "taskHandoffs", "rows": rows}}})
}

func (c handoffCandidate) pending(ctx context.Context, files []handoffDeliverable) (bool, error) {
	if _, err := os.Stat(c.path); err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return false, nil
		}
		return false, err
	}
	common, err := gitCommonDir(ctx, c.project)
	if err != nil {
		return false, err
	}
	actual, err := gitCommonDir(ctx, c.path)
	if err != nil {
		return false, err
	}
	dir, err := branchRequired(ctx, c.path, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return false, err
	}
	if common == nil || actual == nil || *common != *actual || canonicalBranchPath(dir) == *common {
		return false, errors.New("checkout ownership changed")
	}
	root, err := branchRequired(ctx, c.path, "rev-parse", "--show-toplevel")
	if err != nil {
		return false, err
	}
	changes := map[string]bool{}
	collect := func(skip int, args ...string) error {
		raw, ok, err := repoGitRaw(ctx, root, args...)
		if err != nil {
			return err
		}
		if !ok {
			return errors.New("could not inspect checkout changes")
		}
		for _, path := range strings.Split(raw, "\x00") {
			if len(path) > skip {
				changes[path[skip:]] = true
			}
		}
		return nil
	}
	if err = collect(3, "status", "--porcelain=v1", "--no-renames", "--untracked-files=all", "-z"); err != nil {
		return false, err
	}
	head, err := branchRequired(ctx, root, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return false, err
	}
	refs := []string{"refs/heads/" + c.qa}
	if c.base != nil {
		refs = append(refs, *c.base)
	}
	var targets []string
	for _, ref := range refs {
		// HEAD as a base always denotes the project checkout.
		sha, err := branchOptional(ctx, c.project, "rev-parse", "--verify", "--quiet", "--end-of-options", ref+"^{commit}")
		if err != nil {
			return false, err
		}
		if sha != nil && !slices.Contains(targets, *sha) {
			targets = append(targets, *sha)
		}
	}
	if len(targets) == 0 {
		return false, errors.New("checkout integration branch is unavailable")
	}
	ahead, err := branchRequired(ctx, root, append([]string{"rev-list", "--max-count=1", head, "--not"}, targets...)...)
	if err != nil {
		return false, err
	}
	if ahead != "" {
		forks, err := handoffForks(ctx, root, head, targets)
		if err != nil {
			return false, err
		}
		for _, fork := range forks {
			if err = collect(0, "diff", "--no-ext-diff", "--no-renames", "--name-only", "-z", fork, head); err != nil {
				return false, err
			}
		}
	}
	for path := range changes {
		covered := false
		for _, d := range files {
			if d.covers(ctx, filepath.Join(root, path)) {
				covered = true
				break
			}
		}
		if !covered {
			return true, nil
		}
	}
	return false, nil
}

// Independent forks exclude inherited changes. Git cherry recognizes
// submitted patches even after their commit identities changed in a rebase.
func handoffForks(ctx context.Context, root, head string, targets []string) ([]string, error) {
	var forks []string
	for _, sha := range targets {
		fork, err := branchOptional(ctx, root, "merge-base", head, sha)
		if err != nil {
			return nil, err
		}
		if fork != nil {
			forks = append(forks, *fork)
		}
	}
	if len(forks) == 0 {
		return nil, errors.New("checkout has no common ancestor with the integration branches")
	}
	raw, err := branchRequired(ctx, root, append([]string{"merge-base", "--independent"}, forks...)...)
	if err != nil {
		return nil, err
	}
	var result []string
	for _, fork := range strings.Fields(raw) {
		equivalent := false
		for _, target := range targets {
			patches, err := branchRequired(ctx, root, "cherry", target, head, fork)
			if err != nil {
				return nil, err
			}
			same := patches != ""
			for _, line := range strings.Split(patches, "\n") {
				same = same && strings.HasPrefix(line, "- ")
			}
			equivalent = equivalent || same
		}
		if !equivalent {
			result = append(result, fork)
		}
	}
	return result, nil
}

func (d handoffDeliverable) covers(ctx context.Context, path string) bool {
	source := d.Path
	if d.SourcePath != nil {
		source = *d.SourcePath
	}
	rel, err := filepath.Rel(source, path)
	if err != nil || !filepath.IsLocal(rel) || rel != "." && !d.Directory {
		return false
	}
	snapshot := filepath.Join(d.Path, rel)
	left, err := os.Lstat(path)
	if err != nil || !left.Mode().IsRegular() {
		return false
	}
	right, err := os.Lstat(snapshot)
	if err != nil || !right.Mode().IsRegular() || left.Size() != right.Size() || (left.Mode()^right.Mode())&0111 != 0 {
		return false
	}
	if path == snapshot {
		return true
	}
	a, err := os.Open(path)
	if err != nil {
		return false
	}
	defer a.Close()
	b, err := os.Open(snapshot)
	if err != nil {
		return false
	}
	defer b.Close()
	var x, y [32768]byte
	for ctx.Err() == nil {
		n, e := io.ReadFull(a, x[:])
		m, f := io.ReadFull(b, y[:])
		if n != m || !bytes.Equal(x[:n], y[:m]) {
			return false
		}
		if e != nil || f != nil {
			return e == f && (e == io.EOF || e == io.ErrUnexpectedEOF)
		}
	}
	return false
}
