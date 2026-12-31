package storage

import (
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CustomCommandSetting is a stored command definition. Decoding never
// executes its script or accesses its shell.
type CustomCommandSetting struct {
	ID             string  `json:"id"`
	Name           *string `json:"name,omitempty"`
	Icon           string  `json:"icon"`
	Shell          *string `json:"shell,omitempty"`
	Script         string  `json:"script"`
	CloseOnSuccess bool    `json:"close_on_success"`
	CreatedByTask  *string `json:"created_by_task,omitempty"`
}

// ValidEmployeeIcon follows CustomCommandIcon::EMPLOYEE. The bot icon is
// reserved for user-defined commands.
func ValidEmployeeIcon(icon string) bool {
	return icon != "bot" && validCustomCommandIcon(icon)
}

func validCustomCommandIcon(icon string) bool {
	switch icon {
	case "terminal", "command", "zap", "wrench", "gauge", "package", "git_branch", "git_hub", "folder", "file", "search", "globe", "server", "cloud_upload", "download", "bot", "sparkle", "star", "target", "queue", "compose", "chart", "refresh", "archive", "bug", "languages", "database", "circle_check", "beaker", "git_merge", "eye", "pencil", "folder_search", "file_text", "lock", "fork", "brain":
		return true
	default:
		return false
	}
}

func decodeCustomCommandSettings(raw json.RawMessage) ([]CustomCommandSetting, error) {
	if len(raw) == 0 {
		return []CustomCommandSetting{}, nil
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil || entries == nil {
		return nil, invalidSettings()
	}
	commands := make([]CustomCommandSetting, 0, len(entries))
	for _, rawEntry := range entries {
		fields, err := strictFields(rawEntry, "id", "name", "icon", "shell", "script", "close_on_success", "created_by_task")
		if err != nil {
			return nil, invalidSettings()
		}
		var cmd CustomCommandSetting
		id, err := requiredAutoPromptString(fields["id"])
		if err != nil {
			return nil, invalidSettings()
		}
		cmd.ID, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, invalidSettings()
		}
		cmd.Script, err = requiredAutoPromptString(fields["script"])
		if err != nil {
			return nil, invalidSettings()
		}
		cmd.Name, err = optionalInferenceString(fields["name"])
		if err != nil {
			return nil, err
		}
		cmd.Shell, err = optionalInferenceString(fields["shell"])
		if err != nil {
			return nil, err
		}
		cmd.Icon = "terminal"
		if icon, ok := fields["icon"]; ok {
			var value *string
			if json.Unmarshal(icon, &value) != nil || value == nil || !validCustomCommandIcon(*value) {
				return nil, invalidSettings()
			}
			cmd.Icon = *value
		}
		if rawClose, ok := fields["close_on_success"]; ok {
			var value *bool
			if json.Unmarshal(rawClose, &value) != nil || value == nil {
				return nil, invalidSettings()
			}
			cmd.CloseOnSuccess = *value
		}
		task, err := optionalInferenceString(fields["created_by_task"])
		if err != nil {
			return nil, err
		}
		if task != nil {
			normalized, err := wireuuid.Normalize(*task)
			if err != nil {
				return nil, invalidSettings()
			}
			cmd.CreatedByTask = &normalized
		}
		commands = append(commands, cmd)
	}
	return commands, nil
}
