package backend

import (
	"encoding/json"
	"errors"
	"strings"
)

type agentTranscriptItem struct {
	Turn    *uint64 `json:"turn,omitempty"`
	Kind    string  `json:"kind"`
	Role    *string `json:"role,omitempty"`
	Content string  `json:"content"`
}

type agentTranscript struct {
	TaskID    string                `json:"taskId"`
	Title     string                `json:"title"`
	Provider  string                `json:"provider"`
	Status    string                `json:"status"`
	Items     []agentTranscriptItem `json:"items"`
	Truncated bool                  `json:"truncated,omitempty"`
}

func truncateAgentText(s string, cap int) string {
	count := 0
	for pos := range s {
		if count == cap {
			return s[:pos] + " […]"
		}
		count++
	}
	return s
}

// agentVisibleText mirrors the desktop atom markup: reference metadata is
// hidden, while escaped label text remains visible to a transcript reader.
func agentVisibleText(text string) string {
	chars := []rune(text)
	var out strings.Builder
	inAtom := false
	for i := 0; i < len(chars); i++ {
		ch := chars[i]
		switch ch {
		case '\ufff9':
			inAtom = true
			if i+1 < len(chars) && chars[i+1] == '\ufffb' {
				i++
				if i+1 < len(chars) {
					i++
				}
			}
			count := 0
			for i+1+count < len(chars) && count < 33 && chars[i+1+count] >= '\ufe00' && chars[i+1+count] <= '\ufe0f' {
				count++
			}
			if count == 32 {
				i += 32
			}
		case '\ufffa':
			inAtom = false
		case '\\':
			if inAtom && i+1 < len(chars) {
				next := chars[i+1]
				i++
				if !strings.ContainsRune("\\`*_[]", next) {
					out.WriteRune('\\')
				}
				out.WriteRune(next)
			} else {
				out.WriteRune(ch)
			}
		default:
			out.WriteRune(ch)
		}
	}
	return out.String()
}

func buildAgentTranscript(raw map[string]json.RawMessage, wanted *uint64) (agentTranscript, error) {
	encoded, err := json.Marshal(raw)
	if err != nil {
		return agentTranscript{}, err
	}
	var s struct {
		ID        string  `json:"id"`
		Title     string  `json:"title"`
		AutoTitle *string `json:"auto_title"`
		Provider  string  `json:"provider"`
		Status    string  `json:"status"`
		Turns     []struct {
			ID    string `json:"id"`
			Count uint64 `json:"turn_count"`
		} `json:"turns"`
		Messages []struct {
			TurnID  *string `json:"turn_id"`
			Role    string  `json:"role"`
			Content string  `json:"content"`
			Display *string `json:"display_content"`
			Hidden  bool    `json:"hidden"`
		} `json:"messages"`
		Blocks []struct {
			TurnID  *string `json:"turn_id"`
			After   uint64  `json:"after_message"`
			Content struct {
				Kind string          `json:"kind"`
				Data json.RawMessage `json:"data"`
			} `json:"content"`
		} `json:"transcript_blocks"`
	}
	if json.Unmarshal(encoded, &s) != nil || s.ID == "" || s.Provider == "" || s.Status == "" {
		return agentTranscript{}, errors.New("invalid task transcript")
	}
	title := s.Title
	if title == "New task" || strings.TrimSpace(title) == "" {
		title = "New task"
		if s.AutoTitle != nil && strings.TrimSpace(*s.AutoTitle) != "" {
			title = *s.AutoTitle
		}
	}
	result := agentTranscript{TaskID: s.ID, Title: title, Provider: s.Provider, Status: s.Status, Items: []agentTranscriptItem{}}
	turns := make(map[string]uint64, len(s.Turns))
	found := false
	for _, turn := range s.Turns {
		turns[turn.ID] = turn.Count
		if wanted != nil && turn.Count == *wanted {
			found = true
		}
	}
	if wanted != nil && !found {
		return agentTranscript{}, errors.New("task has no such turn")
	}
	turnFor := func(id *string) *uint64 {
		if id == nil {
			return nil
		}
		n, ok := turns[*id]
		if !ok {
			return nil
		}
		return &n
	}
	matches := func(id *string) bool {
		if wanted == nil {
			return true
		}
		n := turnFor(id)
		return n != nil && *n == *wanted
	}
	for pos := 0; pos <= len(s.Messages); pos++ {
		for _, block := range s.Blocks {
			if block.After != uint64(pos) || !matches(block.TurnID) {
				continue
			}
			if block.Content.Kind == "reasoning" {
				continue
			}
			if block.Content.Kind != "activities" {
				return agentTranscript{}, errors.New("invalid transcript block")
			}
			var activities []struct {
				Title     string           `json:"title"`
				Detail    *string          `json:"detail"`
				Arguments *string          `json:"arguments"`
				Output    *string          `json:"output"`
				Reasoning *json.RawMessage `json:"reasoning"`
			}
			if json.Unmarshal(block.Content.Data, &activities) != nil {
				return agentTranscript{}, errors.New("invalid transcript activities")
			}
			for _, activity := range activities {
				if activity.Reasoning != nil {
					continue
				}
				text := activity.Title
				for _, field := range []*string{activity.Detail, activity.Arguments} {
					if field != nil && strings.TrimSpace(*field) != "" {
						text += "\n    " + strings.TrimSpace(*field)
					}
				}
				text = strings.TrimSpace(text)
				if text != "" {
					text = truncateAgentText(text, 4096)
				}
				if activity.Output != nil && strings.TrimSpace(*activity.Output) != "" {
					text += "\n    " + truncateAgentText(strings.TrimSpace(*activity.Output), 8192)
				}
				if text != "" {
					result.Items = append(result.Items, agentTranscriptItem{Turn: turnFor(block.TurnID), Kind: "activity", Content: text})
				}
			}
		}
		if pos == len(s.Messages) {
			continue
		}
		message := s.Messages[pos]
		if message.Hidden || !matches(message.TurnID) {
			continue
		}
		text := message.Content
		if message.Display != nil {
			text = *message.Display
		}
		text = strings.TrimSpace(agentVisibleText(text))
		if text == "" {
			continue
		}
		role := message.Role
		result.Items = append(result.Items, agentTranscriptItem{Turn: turnFor(message.TurnID), Kind: "message", Role: &role, Content: truncateAgentText(text, 8192)})
	}
	if wanted == nil {
		size := 0
		for _, item := range result.Items {
			size += len(item.Content)
		}
		first := 0
		for size > 128*1024 && first < len(result.Items) {
			size -= len(result.Items[first].Content)
			first++
			result.Truncated = true
		}
		if first > 0 {
			result.Items = result.Items[first:]
		}
	}
	return result, nil
}
