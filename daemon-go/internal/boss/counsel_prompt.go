package boss

import (
	_ "embed"
	"encoding/json"
	"errors"
	"sort"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

//go:embed counsel_prompt.txt
var counselPrompt string

// CounselContext exposes only session metadata. Transcript access still
// passes through the scoped history service.
func CounselContext(raw json.RawMessage, task string, projects []storage.Project, sessions []storage.SessionListEntry) (string, error) {
	fields, err := CounselState(raw, task)
	if err != nil {
		return "", err
	}
	var records []map[string]json.RawMessage
	if err = json.Unmarshal(fields["recommendations"], &records); err != nil {
		return "", err
	}
	shown := []map[string]any{}
	seen := map[string]bool{}
	add := func(record map[string]json.RawMessage) error {
		id, err := continuityUUID(record, "id")
		if err != nil {
			return err
		}
		if seen[id] {
			return nil
		}
		seen[id] = true
		preview := map[string]any{}
		for _, key := range []string{"id", "revision", "title", "status", "sources", "bossSessionId", "approvedRevision", "deliveryError"} {
			preview[key] = record[key]
		}
		instruction, err := continuityRequired[string](record, "instruction")
		if err != nil {
			return err
		}
		preview["instructionPreview"] = clipWorkText(instruction, 800)
		preview["completionEvidence"] = nil
		if continuityPresent(record["completionEvidence"]) {
			evidence, err := continuityRequired[string](record, "completionEvidence")
			if err != nil {
				return err
			}
			preview["completionEvidence"] = clipWorkText(evidence, 300)
		}
		shown = append(shown, preview)
		return nil
	}
	for _, record := range records {
		if status := string(record["status"]); status == `"proposed"` || status == `"later"` {
			if err := add(record); err != nil {
				return "", err
			}
		}
	}
	for i := len(records) - 1; i >= max(0, len(records)-9); i-- {
		if err := add(records[i]); err != nil {
			return "", err
		}
	}
	encoded, err := json.Marshal(shown)
	if err != nil {
		return "", err
	}
	byID := map[string]storage.Project{}
	for _, project := range projects {
		byID[project.ID] = project
	}
	type entry struct {
		ID       string  `json:"id"`
		Title    string  `json:"title"`
		Project  *string `json:"project"`
		Status   string  `json:"status"`
		Updated  uint64  `json:"updatedAt"`
		Archived bool    `json:"archived"`
	}
	recent := []entry{}
	for _, session := range sessions {
		row := session.Projection
		if !session.Started || continuityPresent(row["side_chat_of"]) || continuityPresent(row["friend_peer_id"]) {
			continue
		}
		var e entry
		var project string
		if json.Unmarshal(row["id"], &e.ID) != nil || json.Unmarshal(row["project_id"], &project) != nil {
			return "", errors.New("invalid Counsel session index")
		}
		if e.ID == task {
			continue
		}
		if p, ok := byID[project]; ok {
			if p.FriendPeerID != nil || p.Kind != nil && *p.Kind == "friends" {
				continue
			}
			name := clipWorkText(p.Name, 80)
			e.Project = &name
		}
		_ = json.Unmarshal(row["title"], &e.Title)
		if e.Title == "New task" || strings.TrimSpace(e.Title) == "" {
			var auto string
			if json.Unmarshal(row["auto_title"], &auto) == nil && strings.TrimSpace(auto) != "" {
				e.Title = auto
			} else {
				e.Title = "New task"
			}
		}
		e.Title = clipWorkText(e.Title, 120)
		_ = json.Unmarshal(row["updated_at"], &e.Updated)
		_ = json.Unmarshal(row["status"], &e.Status)
		e.Archived = continuityPresent(row["archived_at"])
		recent = append(recent, e)
	}
	sort.Slice(recent, func(i, j int) bool {
		if recent[i].Updated == recent[j].Updated {
			return recent[i].ID < recent[j].ID
		}
		return recent[i].Updated > recent[j].Updated
	})
	index, err := json.Marshal(recent[:min(len(recent), 20)])
	if err != nil {
		return "", err
	}
	return "<goddard-counsel-recent-sessions>\nRecent session index, including archives. Read relevant transcripts before drawing conclusions; titles and status alone do not establish what is still owed.\n" + string(index) + "\n</goddard-counsel-recent-sessions>\n\n" + strings.Replace(counselPrompt, "{records}", string(encoded), 1) + "\n", nil
}
