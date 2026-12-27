package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

const issueFields = "number,title,url,state,stateReason,author,labels,assignees,createdAt,updatedAt"

type ghUser struct{ Login string }
type ghLabel struct{ Name string }
type ghComment struct {
	Author         *ghUser
	Body           string
	URL, CreatedAt *string
}

type ghIssue struct {
	Number                     *uint64
	Title, URL, State          *string
	StateReason                string
	Author                     *ghUser
	Labels                     []ghLabel
	Assignees                  []ghUser
	CreatedAt, UpdatedAt, Body *string
	Comments                   []ghComment
}

func ghTime(value *string) *uint64 {
	if value == nil {
		return nil
	}
	parsed, err := time.Parse(time.RFC3339, *value)
	if err != nil || parsed.Unix() < 0 {
		return nil
	}
	n := uint64(parsed.Unix())
	return &n
}

func ghComments(rows []ghComment) []map[string]any {
	result := make([]map[string]any, 0, len(rows))
	for _, row := range rows {
		item := map[string]any{"body": row.Body}
		if row.Author != nil {
			item["author"] = row.Author.Login
		}
		if row.URL != nil {
			item["url"] = *row.URL
		}
		if stamp := ghTime(row.CreatedAt); stamp != nil {
			item["createdAt"] = *stamp
		}
		result = append(result, item)
	}
	return result
}

func (i ghIssue) summary(detail bool) (map[string]any, error) {
	if i.Number == nil || i.Title == nil || i.URL == nil || i.State == nil {
		if detail {
			return nil, ghParseError("issue view")
		}
		return nil, ghParseError("issue list")
	}
	state := "open"
	if *i.State == "CLOSED" {
		state = "closed"
	} else if *i.State != "OPEN" && !detail {
		return nil, nil
	}
	labels := make([]string, 0, len(i.Labels))
	for _, label := range i.Labels {
		labels = append(labels, label.Name)
	}
	assignees := make([]string, 0, len(i.Assignees))
	for _, user := range i.Assignees {
		assignees = append(assignees, user.Login)
	}
	result := map[string]any{"number": *i.Number, "title": *i.Title, "url": *i.URL, "state": state, "labels": labels, "assignees": assignees}
	if reason := map[string]string{"COMPLETED": "completed", "NOT_PLANNED": "notPlanned", "REOPENED": "reopened"}[i.StateReason]; reason != "" {
		result["stateReason"] = reason
	}
	if i.Author != nil {
		result["author"] = i.Author.Login
	}
	if stamp := ghTime(i.CreatedAt); stamp != nil {
		result["createdAt"] = *stamp
	}
	if stamp := ghTime(i.UpdatedAt); stamp != nil {
		result["updatedAt"] = *stamp
	}
	return result, nil
}

func ghListArgs(fields map[string]json.RawMessage, kind, limit, keys string) ([]string, error) {
	var state string
	if requiredWorkspaceString(fields, "state", &state) != nil || (state != "open" && state != "closed" && state != "all") {
		return nil, errors.New("invalid work item state")
	}
	args := []string{kind, "list", "--state", state, "--limit", limit, "--json", keys}
	var query string
	if v := fields["query"]; v != nil && json.Unmarshal(v, &query) != nil {
		return nil, errors.New("invalid work item query")
	}
	if query = strings.TrimSpace(query); query != "" {
		args = append(args, "--search", query)
	}
	return args, nil
}

func ghNumber(fields map[string]json.RawMessage) (string, error) {
	var number *uint64
	if json.Unmarshal(fields["number"], &number) != nil || number == nil {
		return "", errors.New("invalid work item number")
	}
	return strconv.FormatUint(*number, 10), nil
}

func (c ghClient) issueAction(ctx context.Context, action string, fields map[string]json.RawMessage) (json.RawMessage, error) {
	switch action {
	case "createIssue":
		return c.createIssue(ctx, fields["input"])
	case "listIssues":
		args, err := ghListArgs(fields, "issue", "100", issueFields)
		if err != nil {
			return nil, err
		}
		var rows []ghIssue
		ok, err := c.read(ctx, &rows, args...)
		if err != nil {
			return nil, err
		}
		var entries []map[string]any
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
		return workspaceResult(map[string]any{"type": "issues", "entries": entries})
	}
	number, err := ghNumber(fields)
	if err != nil {
		return nil, err
	}
	if action == "postWorkItemComment" {
		var kind, body string
		if requiredWorkspaceString(fields, "kind", &kind) != nil || requiredWorkspaceString(fields, "body", &body) != nil {
			return nil, errors.New("invalid work item comment")
		}
		if kind == "pullRequest" {
			kind = "pr"
		} else if kind != "issue" {
			return nil, errors.New("invalid work item kind")
		}
		if _, err := c.write(ctx, kind, "comment", number, "--body", body); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "ack"})
	}
	var row ghIssue
	ok, err := c.read(ctx, &row, "issue", "view", number, "--json", issueFields+",body,comments")
	if err != nil {
		return nil, err
	}
	var detail map[string]any
	if ok {
		summary, err := row.summary(true)
		if err != nil {
			return nil, err
		}
		detail = map[string]any{"summary": summary, "comments": ghComments(row.Comments)}
		if row.Body != nil {
			detail["body"] = *row.Body
		}
	}
	return workspaceResult(map[string]any{"type": "issue", "detail": detail})
}

func (c ghClient) write(ctx context.Context, args ...string) (string, error) {
	out := helperOutput{limit: 1 << 20}
	message, err := c.run(ctx, &out, args...)
	if err != nil {
		var exit *exec.ExitError
		if !errors.As(err, &exit) {
			return "", fmt.Errorf("could not run `gh`: %w", err)
		}
		if message == "" {
			message = "the GitHub CLI rejected the request"
		}
		return "", errors.New(message)
	}
	if out.overflow {
		return "", errors.New("GitHub CLI response too large")
	}
	return strings.TrimSpace(out.buf.String()), nil
}

func (c ghClient) createIssue(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "title", "body", "labels", "assignees", "milestone")
	if err != nil {
		return nil, err
	}
	var title, body string
	if err := requiredWorkspaceString(fields, "title", &title); err != nil {
		return nil, err
	}
	if fields["body"] != nil {
		if err := requiredWorkspaceString(fields, "body", &body); err != nil {
			return nil, err
		}
	}
	args := []string{"issue", "create", "--title", title, "--body", body}
	for _, key := range []string{"labels", "assignees"} {
		if fields[key] == nil {
			continue
		}
		var values []*string
		if json.Unmarshal(fields[key], &values) != nil || values == nil {
			return nil, fmt.Errorf("invalid issue %s", key)
		}
		for _, value := range values {
			if value == nil {
				return nil, fmt.Errorf("invalid issue %s", key)
			}
			args = append(args, "--"+strings.TrimSuffix(key, "s"), *value)
		}
	}
	var milestone string
	if v := fields["milestone"]; v != nil && json.Unmarshal(v, &milestone) != nil {
		return nil, errors.New("invalid milestone")
	}
	if milestone = strings.TrimSpace(milestone); milestone != "" {
		args = append(args, "--milestone", milestone)
	}
	url, err := c.write(ctx, args...)
	if err != nil {
		return nil, err
	}
	var number *uint64
	parts := strings.Split(strings.TrimRight(url, "/"), "/")
	if len(parts) >= 2 && parts[len(parts)-2] == "issues" {
		if n, err := strconv.ParseUint(parts[len(parts)-1], 10, 64); err == nil {
			number = &n
		}
	}
	return workspaceResult(map[string]any{"type": "issueCreated", "number": number, "url": url})
}
