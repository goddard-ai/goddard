package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

const githubAPI = "https://api.github.com"

func (c ghClient) notifications(ctx context.Context, action string, raw json.RawMessage, transport http.RoundTripper) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "thread_id", "repo", "all", "etag", "if_modified_since")
	if err != nil {
		return nil, err
	}
	method, path := "PATCH", "notifications"
	switch action {
	case "listNotifications":
		var all *bool
		if json.Unmarshal(fields["all"], &all) != nil || all == nil {
			return nil, errors.New("invalid notification filter")
		}
		var etag, since string
		for key, dest := range map[string]*string{"etag": &etag, "if_modified_since": &since} {
			if value := fields[key]; value != nil && json.Unmarshal(value, dest) != nil {
				return nil, errors.New("invalid notification validator")
			}
		}
		poll, err := c.notificationPoll(ctx, *all, etag, since, transport)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "notifications", "poll": poll})
	case "markNotificationRead", "markNotificationDone":
		var id string
		if requiredWorkspaceString(fields, "thread_id", &id) != nil || id == "" || strings.Trim(id, "0123456789") != "" {
			return nil, errors.New("invalid notification thread")
		}
		path += "/threads/" + id
		if action == "markNotificationDone" {
			method = "DELETE"
		}
	case "markRepoNotificationsRead":
		var repo string
		if err := requiredWorkspaceString(fields, "repo", &repo); err != nil {
			return nil, err
		}
		parts := strings.Split(repo, "/")
		if len(parts) != 2 {
			return nil, errors.New("invalid notification repository")
		}
		for _, part := range parts {
			if part == "" || part == "." || part == ".." || strings.Trim(part, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.") != "" {
				return nil, errors.New("invalid notification repository")
			}
		}
		method, path = "PUT", "repos/"+repo+"/notifications"
	case "markAllNotificationsRead":
	default:
		return nil, errors.New("invalid notification action")
	}
	if _, err := c.write(ctx, "api", "-X", method, path); err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func (c ghClient) notificationPoll(ctx context.Context, all bool, etag, since string, transport http.RoundTripper) (map[string]any, error) {
	unavailable := func(reason string) map[string]any {
		return map[string]any{"status": "unavailable", "availability": reason}
	}
	probe, cancel := context.WithTimeout(ctx, 5*time.Second)
	out := helperOutput{limit: 16 << 10}
	_, err := c.run(probe, &out, "auth", "token")
	cancel()
	if errors.Is(err, exec.ErrNotFound) {
		return unavailable("missingCli"), nil
	}
	var exit *exec.ExitError
	if out.overflow || err != nil && !errors.As(err, &exit) {
		return nil, errors.New("could not read GitHub inbox credentials")
	}
	token := strings.TrimSpace(out.buf.String())
	if err != nil || token == "" {
		return unavailable("unauthenticated"), nil
	}
	endpoint := githubAPI + "/notifications?per_page=50"
	if all {
		endpoint += "&all=true"
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("Accept", "application/vnd.github+json")
	req.Header.Set("X-GitHub-Api-Version", "2022-11-28")
	req.Header.Set("User-Agent", "waku")
	if etag != "" {
		req.Header.Set("If-None-Match", etag)
	}
	if since != "" {
		req.Header.Set("If-Modified-Since", since)
	}
	client := http.Client{Timeout: 30 * time.Second, Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	resp, err := client.Do(req)
	if err != nil {
		return nil, errors.New("could not fetch GitHub notifications")
	}
	defer resp.Body.Close()
	poll := map[string]any{}
	if interval, err := strconv.ParseUint(resp.Header.Get("X-Poll-Interval"), 10, 64); err == nil {
		poll["poll_interval_seconds"] = interval
	}
	switch resp.StatusCode {
	case http.StatusNotModified:
		poll["status"] = "unchanged"
		return poll, nil
	case http.StatusUnauthorized:
		return unavailable("unauthenticated"), nil
	case http.StatusOK:
	default:
		return nil, fmt.Errorf("the notifications endpoint returned HTTP %d", resp.StatusCode)
	}
	const limit = 16 << 20
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	var rows []ghNotification
	if err != nil || len(data) > limit || json.Unmarshal(data, &rows) != nil || rows == nil {
		return nil, errors.New("could not parse the notifications response")
	}
	threads := make([]map[string]any, 0, len(rows))
	for _, row := range rows {
		if row.ID == nil || row.Subject == nil || row.Repository.Name == nil || row.Repository.URL == nil {
			return nil, errors.New("could not parse the notifications response")
		}
		threads = append(threads, row.thread())
	}
	poll["status"], poll["threads"] = "changed", threads
	if value := resp.Header.Get("ETag"); value != "" {
		poll["etag"] = value
	}
	if value := resp.Header.Get("Last-Modified"); value != "" {
		poll["last_modified"] = value
	}
	return poll, nil
}

type ghNotification struct {
	ID      *string
	Unread  bool
	Reason  string
	Updated *string `json:"updated_at"`
	Subject *struct {
		Title, URL, Type string
		Comment          string `json:"latest_comment_url"`
	}
	Repository struct {
		Name *string `json:"full_name"`
		URL  *string `json:"html_url"`
	}
}

func (n ghNotification) thread() map[string]any {
	kind := "other"
	switch value := n.Subject.Type; value {
	case "PullRequest", "Issue", "Discussion", "Release", "Commit", "CheckSuite", "WorkflowRun", "RepositoryInvitation", "RepositoryVulnerabilityAlert":
		kind = strings.ToLower(value[:1]) + value[1:]
	}
	reason := map[string]string{"assign": "assign", "author": "author", "ci_activity": "ciActivity", "comment": "comment", "invitation": "invitation", "manual": "manual", "mention": "mention", "review_requested": "reviewRequested", "security_alert": "securityAlert", "state_change": "stateChange", "subscribed": "subscribed", "team_mention": "teamMention"}[n.Reason]
	if reason == "" {
		reason = "other"
	}
	updated := uint64(0)
	if t := ghTime(n.Updated); t != nil {
		updated = *t
	}
	result := map[string]any{"id": *n.ID, "unread": n.Unread, "reason": reason, "repo": *n.Repository.Name, "repoUrl": *n.Repository.URL, "subjectType": kind, "title": n.Subject.Title, "updatedAt": updated}
	if kind == "pullRequest" || kind == "issue" {
		url := n.Subject.URL
		if number, err := strconv.ParseUint(url[strings.LastIndexByte(url, '/')+1:], 10, 64); err == nil {
			result["number"] = number
		}
	}
	if web := notificationLink(n.Subject.URL, n.Subject.Comment); web != "" {
		result["url"] = web
	}
	return result
}

func notificationLink(subject, comment string) string {
	const prefix = githubAPI + "/repos/"
	path, ok := strings.CutPrefix(subject, prefix)
	if !ok {
		return ""
	}
	parts := strings.Split(path, "/")
	if len(parts) < 3 {
		return ""
	}
	kind := map[string]string{"pulls": "pull", "issues": "issues", "commits": "commit", "releases": "releases", "discussions": "discussions"}[parts[2]]
	if kind == "" {
		return ""
	}
	parts[2] = kind
	web := "https://github.com/" + strings.Join(parts, "/")
	path, ok = strings.CutPrefix(comment, prefix)
	if !ok {
		return web
	}
	parts = strings.Split(path, "/")
	if len(parts) == 4 && parts[2] == "comments" {
		return web + "#commitcomment-" + parts[3]
	}
	if len(parts) == 5 && parts[3] == "comments" {
		anchor := map[string]string{"issues": "issuecomment-", "pulls": "discussion_r", "discussions": "discussioncomment-"}[parts[2]]
		if anchor != "" {
			return web + "#" + anchor + parts[4]
		}
	}
	return web
}
