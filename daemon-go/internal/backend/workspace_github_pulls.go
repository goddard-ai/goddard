package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"time"
)

const prFields = "number,title,url,state,isDraft,author,headRefName,baseRefName,createdAt,updatedAt,reviewDecision,statusCheckRollup,additions,deletions"
const branchPRFields = "number,title,url,state,isDraft,baseRefName,createdAt,updatedAt,reviewDecision,statusCheckRollup,additions,deletions"

type ghPull struct {
	Number                     *uint64
	Title, URL, State          *string
	IsDraft                    bool
	Author                     *ghUser
	HeadRefName                *string
	BaseRefName                string
	CreatedAt, UpdatedAt, Body *string
	ReviewDecision             string
	StatusCheckRollup          []ghCheck
	Additions, Deletions       *uint64
	Comments                   []ghComment
	Commits                    []struct {
		OID             *string
		MessageHeadline string
		AuthoredDate    *string
		Authors         []ghUser
	}
	Files []struct {
		Path      *string `json:"path"`
		Additions *uint64 `json:"additions,omitempty"`
		Deletions *uint64 `json:"deletions,omitempty"`
	}
}

func (c ghClient) pullRequestAction(ctx context.Context, action string, fields map[string]json.RawMessage) (json.RawMessage, error) {
	if action == "listPullRequests" || action == "listRepoPullRequests" {
		var args []string
		if action == "listPullRequests" {
			var head string
			if err := requiredWorkspaceString(fields, "head_branch", &head); err != nil {
				return nil, err
			}
			args = []string{"pr", "list", "--head", head, "--state", "all", "--limit", "30", "--json", branchPRFields}
			var cancel context.CancelFunc
			ctx, cancel = context.WithTimeout(ctx, 10*time.Second)
			defer cancel()
		} else {
			var err error
			args, err = ghListArgs(fields, "pr", "100", prFields)
			if err != nil {
				return nil, err
			}
		}
		var rows []ghPull
		var entries []map[string]any
		ok, err := c.read(ctx, &rows, args...)
		if err != nil && !errors.Is(err, context.DeadlineExceeded) {
			return nil, err
		}
		if ok {
			entries = make([]map[string]any, 0, len(rows))
		}
		for _, row := range rows {
			entry, err := row.summary(false)
			if err != nil {
				return nil, err
			}
			if entry != nil {
				entries = append(entries, entry)
			}
		}
		return workspaceResult(map[string]any{"type": "pullRequests", "entries": entries})
	}
	number, err := ghNumber(fields)
	if err != nil {
		return nil, err
	}
	if action == "fetchPullRequestHead" {
		var branch string
		if err := requiredWorkspaceString(fields, "branch", &branch); err != nil {
			return nil, err
		}
		branch = strings.TrimPrefix(branch, "refs/heads/")
		if branch == "" || strings.HasPrefix(branch, "-") || strings.HasPrefix(branch, "refs/") {
			return nil, errors.New("invalid pull request branch")
		}
		target := "refs/heads/" + branch
		if _, err := branchRequired(ctx, c.cwd, "check-ref-format", target); err != nil {
			return nil, err
		}
		if err := syncGit(ctx, c.cwd, "fetch", "origin", "+pull/"+number+"/head:"+target); err != nil {
			return nil, fmt.Errorf("fetching the pull request branch failed: %w", err)
		}
		return workspaceResult(map[string]any{"type": "ack"})
	}
	var row ghPull
	ok, err := c.read(ctx, &row, "pr", "view", number, "--json", prFields+",body,comments,files,commits")
	if err != nil {
		return nil, err
	}
	if !ok {
		return workspaceResult(map[string]any{"type": "pullRequest", "detail": nil})
	}
	summary, err := row.summary(true)
	if err != nil {
		return nil, err
	}
	checks := []map[string]any{}
	for _, check := range row.StatusCheckRollup {
		if entry := check.entry(); entry != nil {
			checks = append(checks, entry)
		}
	}
	commits := []map[string]any{}
	for _, commit := range row.Commits {
		if commit.OID == nil {
			return nil, ghParseError("pr view")
		}
		item := map[string]any{"sha": *commit.OID, "message": commit.MessageHeadline}
		for _, a := range commit.Authors {
			if a.Login != "" {
				item["author"] = a.Login
				break
			}
		}
		if t := ghTime(commit.AuthoredDate); t != nil {
			item["authoredAt"] = *t
		}
		commits = append(commits, item)
	}
	for _, file := range row.Files {
		if file.Path == nil {
			return nil, ghParseError("pr view")
		}
	}
	detail := map[string]any{"summary": summary, "comments": ghComments(row.Comments), "checks": checks, "commits": commits, "files": row.Files, "reviewComments": c.reviewComments(ctx, number)}
	if row.Files == nil {
		detail["files"] = []any{}
	}
	if row.Body != nil {
		detail["body"] = *row.Body
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "pullRequest", "detail": detail})
}

func (p ghPull) summary(detail bool) (map[string]any, error) {
	if p.Number == nil || p.Title == nil || p.URL == nil || p.State == nil {
		if detail {
			return nil, ghParseError("pr view")
		}
		return nil, ghParseError("pr list")
	}
	state := map[string]string{"OPEN": "open", "MERGED": "merged", "CLOSED": "closed"}[*p.State]
	if state == "" {
		if !detail {
			return nil, nil
		}
		state = "open"
	}
	item := map[string]any{"number": *p.Number, "title": *p.Title, "url": *p.URL, "state": state, "isDraft": p.IsDraft, "baseBranch": p.BaseRefName}
	if decision := map[string]string{"APPROVED": "approved", "CHANGES_REQUESTED": "changesRequested", "REVIEW_REQUIRED": "reviewRequired"}[p.ReviewDecision]; decision != "" {
		item["reviewDecision"] = decision
	}
	if p.Author != nil {
		item["author"] = p.Author.Login
	}
	if p.HeadRefName != nil {
		item["headBranch"] = *p.HeadRefName
	}
	for key, value := range map[string]*uint64{"createdAt": ghTime(p.CreatedAt), "updatedAt": ghTime(p.UpdatedAt), "additions": p.Additions, "deletions": p.Deletions} {
		if value != nil {
			item[key] = *value
		}
	}
	if len(p.StatusCheckRollup) > 0 {
		status := "passing"
		for _, check := range p.StatusCheckRollup {
			if check.runStatus() == "failing" || check.commitStatus() == "failing" {
				status = "failing"
				break
			}
			if check.runStatus() == "pending" || check.commitStatus() == "pending" {
				status = "pending"
			}
		}
		item["checkStatus"] = status
	}
	return item, nil
}

type ghCheck struct {
	Name, Context, Status, Conclusion             *string
	State                                         string
	DetailsURL, TargetURL, StartedAt, CompletedAt *string
}

func (c ghCheck) runStatus() string {
	if c.Status == nil {
		return ""
	}
	if *c.Status != "COMPLETED" {
		return "pending"
	}
	if c.Conclusion == nil {
		return ""
	}
	switch *c.Conclusion {
	case "FAILURE", "TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE", "CANCELLED":
		return "failing"
	}
	return "passing"
}
func (c ghCheck) commitStatus() string {
	switch c.State {
	case "FAILURE", "ERROR":
		return "failing"
	case "PENDING", "EXPECTED":
		return "pending"
	case "SUCCESS":
		return "passing"
	}
	return ""
}
func (c ghCheck) entry() map[string]any {
	name := c.Name
	if name == nil {
		name = c.Context
	}
	status := c.runStatus()
	if status == "" {
		status = c.commitStatus()
	}
	if name == nil || status == "" {
		return nil
	}
	item := map[string]any{"name": *name, "status": status}
	link := c.DetailsURL
	if link == nil {
		link = c.TargetURL
	}
	if link != nil {
		item["url"] = *link
		if _, tail, ok := strings.Cut(*link, "/actions/runs/"); ok {
			if i := strings.IndexFunc(tail, func(r rune) bool { return r < '0' || r > '9' }); i >= 0 {
				tail = tail[:i]
			}
			if id, err := strconv.ParseUint(tail, 10, 64); err == nil {
				item["runId"] = id
			}
		}
	}
	start, end := ghTime(c.StartedAt), ghTime(c.CompletedAt)
	if start != nil && end != nil && *end >= *start {
		item["durationSeconds"] = *end - *start
	}
	return item
}

type ghReviewComment struct {
	User          *ghUser
	Body          string
	Path          *string
	Line          *uint64
	Start         *uint64 `json:"start_line"`
	Original      *uint64 `json:"original_line"`
	OriginalStart *uint64 `json:"original_start_line"`
	URL           *string `json:"html_url"`
	Created       *string `json:"created_at"`
}

type inlineComment struct {
	Author  *string `json:"author,omitempty"`
	Body    string  `json:"body"`
	Path    *string `json:"path,omitempty"`
	Line    string  `json:"lineLabel,omitempty"`
	URL     *string `json:"url,omitempty"`
	Created *uint64 `json:"createdAt,omitempty"`
}

func (c ghClient) reviewComments(ctx context.Context, number string) []inlineComment {
	var pages [][]ghReviewComment
	result := []inlineComment{}
	ok, err := c.read(ctx, &pages, "api", "--paginate", "--slurp", "repos/{owner}/{repo}/pulls/"+number+"/comments")
	if !ok || err != nil {
		return result
	}
	for _, page := range pages {
		for _, v := range page {
			item := inlineComment{Body: v.Body, Path: v.Path, URL: v.URL, Created: ghTime(v.Created)}
			if v.User != nil {
				author := strings.TrimSuffix(v.User.Login, "[bot]")
				item.Author = &author
			}
			switch {
			case v.Start != nil && v.Line != nil:
				item.Line = fmt.Sprintf("%d-%d", *v.Start, *v.Line)
			case v.OriginalStart != nil && v.Original != nil:
				item.Line = fmt.Sprintf("%d-%d", *v.OriginalStart, *v.Original)
			case v.Line != nil:
				item.Line = strconv.FormatUint(*v.Line, 10)
			case v.Original != nil:
				item.Line = strconv.FormatUint(*v.Original, 10)
			}
			result = append(result, item)
		}
	}
	sort.SliceStable(result, func(i, j int) bool {
		a, b := result[i].Created, result[j].Created
		return a != nil && (b == nil || *a > *b)
	})
	return result
}
