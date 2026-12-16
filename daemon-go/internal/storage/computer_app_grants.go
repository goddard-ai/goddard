package storage

import "encoding/json"

// ComputerAppGrant records an app permission. Legacy grants default to
// unverified and must never be treated as authorization by a runtime.
type ComputerAppGrant struct {
	BundleID string `json:"bundleId"`
	AppName  string `json:"appName"`
	Verified bool   `json:"verified"`
}

func decodeComputerAppGrants(raw json.RawMessage) ([]ComputerAppGrant, error) {
	if len(raw) == 0 {
		return []ComputerAppGrant{}, nil
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil || entries == nil {
		return nil, invalidSettings()
	}
	grants := make([]ComputerAppGrant, 0, len(entries))
	for _, entry := range entries {
		fields, err := strictFields(entry, "bundleId", "appName", "verified")
		if err != nil {
			return nil, invalidSettings()
		}
		bundle, err := requiredAutoPromptString(fields["bundleId"])
		if err != nil {
			return nil, invalidSettings()
		}
		name, err := requiredAutoPromptString(fields["appName"])
		if err != nil {
			return nil, invalidSettings()
		}
		grant := ComputerAppGrant{BundleID: bundle, AppName: name}
		if rawVerified, ok := fields["verified"]; ok {
			var verified *bool
			if json.Unmarshal(rawVerified, &verified) != nil || verified == nil {
				return nil, invalidSettings()
			}
			grant.Verified = *verified
		}
		grants = append(grants, grant)
	}
	return grants, nil
}
