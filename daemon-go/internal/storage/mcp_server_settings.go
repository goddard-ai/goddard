package storage

import "encoding/json"

// MCPServerSetting is persisted data only. Its command, environment and
// headers must not be logged or executed by the settings decoder.
type MCPServerSetting struct {
	ID        string            `json:"id"`
	Name      string            `json:"name,omitempty"`
	Transport string            `json:"transport"`
	Command   *string           `json:"command,omitempty"`
	Args      []string          `json:"args,omitempty"`
	Env       map[string]string `json:"env,omitempty"`
	URL       *string           `json:"url,omitempty"`
	Headers   map[string]string `json:"headers,omitempty"`
	Providers []string          `json:"providers,omitempty"`
}

func decodeMCPServerSettings(raw json.RawMessage) ([]MCPServerSetting, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil || entries == nil {
		return nil, invalidSettings()
	}
	servers := make([]MCPServerSetting, 0, len(entries))
	for _, entry := range entries {
		fields, err := strictFields(entry, "id", "name", "transport", "providers")
		if err != nil {
			return nil, invalidSettings()
		}
		var s MCPServerSetting
		if s.ID, err = requiredAutoPromptString(fields["id"]); err != nil {
			return nil, invalidSettings()
		}
		if name, ok := fields["name"]; ok {
			if s.Name, err = requiredAutoPromptString(name); err != nil {
				return nil, invalidSettings()
			}
		}
		if s.Transport, err = requiredAutoPromptString(fields["transport"]); err != nil {
			return nil, invalidSettings()
		}
		if rawProviders, ok := fields["providers"]; ok {
			var providers []json.RawMessage
			if json.Unmarshal(rawProviders, &providers) != nil || providers == nil {
				return nil, invalidSettings()
			}
			for _, rawProvider := range providers {
				value, err := requiredAutoPromptString(rawProvider)
				if err != nil {
					return nil, invalidSettings()
				}
				provider, ok := canonicalProvider(value)
				if !ok {
					return nil, invalidSettings()
				}
				s.Providers = append(s.Providers, provider)
			}
		}
		var transportFields map[string]json.RawMessage
		switch s.Transport {
		case "stdio":
			transportFields, err = strictFields(entry, "transport", "command", "args", "env")
		case "http":
			transportFields, err = strictFields(entry, "transport", "url", "headers")
		default:
			return nil, invalidSettings()
		}
		if err != nil {
			return nil, invalidSettings()
		}
		for key, value := range transportFields {
			fields[key] = value
		}
		switch s.Transport {
		case "stdio":
			command, err := requiredAutoPromptString(fields["command"])
			if err != nil {
				return nil, invalidSettings()
			}
			s.Command = &command
			if rawArgs, ok := fields["args"]; ok {
				var args []json.RawMessage
				if json.Unmarshal(rawArgs, &args) != nil || args == nil {
					return nil, invalidSettings()
				}
				for _, rawArg := range args {
					arg, err := requiredAutoPromptString(rawArg)
					if err != nil {
						return nil, invalidSettings()
					}
					s.Args = append(s.Args, arg)
				}
			}
			if s.Env, err = decodeMCPStringMap(fields["env"]); err != nil {
				return nil, err
			}
		case "http":
			url, err := requiredAutoPromptString(fields["url"])
			if err != nil {
				return nil, invalidSettings()
			}
			s.URL = &url
			if s.Headers, err = decodeMCPStringMap(fields["headers"]); err != nil {
				return nil, err
			}
		default:
			return nil, invalidSettings()
		}
		servers = append(servers, s)
	}
	return servers, nil
}

func decodeMCPStringMap(raw json.RawMessage) (map[string]string, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil || fields == nil {
		return nil, invalidSettings()
	}
	result := make(map[string]string, len(fields))
	for key, rawValue := range fields {
		value, err := requiredAutoPromptString(rawValue)
		if err != nil {
			return nil, invalidSettings()
		}
		result[key] = value
	}
	return result, nil
}
