package backend

import (
	"context"
	"encoding/json"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func FriendSessionSource(live *storage.LiveSessions) func(string) []friends.SessionSummary {
	return func(path string) []friends.SessionSummary {
		projects, entries := live.CatalogSnapshot()
		var project string
		for _, p := range projects {
			if p.Path == path {
				project = p.ID
				break
			}
		}
		if project == "" {
			return nil
		}
		var list []friends.SessionSummary
		for _, entry := range entries {
			fields := entry.Projection
			var id string
			if json.Unmarshal(fields["project_id"], &id) != nil || id != project {
				continue
			}
			if raw := fields["archived_at"]; raw != nil && string(raw) != "null" {
				continue
			}
			if raw := fields["side_chat_of"]; raw != nil && string(raw) != "null" {
				continue
			}
			var summary friends.SessionSummary
			if json.Unmarshal(fields["id"], &summary.ID) != nil || json.Unmarshal(fields["title"], &summary.Title) != nil || json.Unmarshal(fields["created_at"], &summary.CreatedAt) != nil || json.Unmarshal(fields["status"], &summary.Status) != nil {
				continue
			}
			_ = json.Unmarshal(fields["auto_title"], &summary.AutoTitle)
			_ = json.Unmarshal(fields["last_reply_at"], &summary.LastReplyAt)
			list = append(list, summary)
		}
		return list
	}
}

// Cache origin lookups for one minute, matching the Rust project resolver.
func FriendRepositories(live *storage.LiveSessions) func(context.Context) []friends.Repository {
	var mu sync.Mutex
	var repos []friends.Repository
	var loaded time.Time
	return func(ctx context.Context) []friends.Repository {
		mu.Lock()
		defer mu.Unlock()
		if time.Since(loaded) < time.Minute {
			return repos
		}
		projects, _ := live.CatalogSnapshot()
		next := make([]friends.Repository, 0, len(projects))
		for _, p := range projects {
			if ctx.Err() != nil {
				return nil
			}
			origin, _ := branchGit(ctx, p.Path, "remote", "get-url", "origin")
			next = append(next, friends.Repository{Path: p.Path, Name: p.Name, Origin: origin})
		}
		if ctx.Err() != nil {
			return nil
		}
		repos, loaded = next, time.Now()
		return repos
	}
}
