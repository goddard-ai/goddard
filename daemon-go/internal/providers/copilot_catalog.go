package providers

import (
	"encoding/json"
	"strings"
)

// ParseCopilotModels projects the SDK's models.list result. A malformed
// selected field rejects the list rather than publishing a partial catalog.
func ParseCopilotModels(raw []byte, tr Translate) ([]Model, bool) {
	if !ValidCatalogJSON(raw) {
		return nil, false
	}
	if tr == nil {
		tr = func(s string) string { return s }
	}
	if !copilotValidate(raw, "list") {
		return nil, false
	}
	root, _ := copilotObject(raw, copilotSchemas["list"])
	var entries []json.RawMessage
	_ = json.Unmarshal(root["models"], &entries)
	var models []Model
	for _, entry := range entries {
		fields, _ := copilotObject(entry, copilotSchemas["model"])
		var id, name string
		_ = json.Unmarshal(fields["id"], &id)
		_ = json.Unmarshal(fields["name"], &name)
		var efforts, tiers []string
		var defaultEffort *string
		_ = json.Unmarshal(fields["supportedReasoningEfforts"], &efforts)
		_ = json.Unmarshal(fields["supportedContextTiers"], &tiers)
		_ = json.Unmarshal(fields["defaultReasoningEffort"], &defaultEffort)
		model := newModel(id, name)
		if len(efforts) > 0 {
			current := efforts[0]
			if defaultEffort != nil {
				for _, v := range efforts {
					if v == *defaultEffort {
						current = *defaultEffort
						break
					}
				}
			}
			for _, v := range efforts {
				model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(v, tr))
			}
			model.DefaultReasoningEffort = stringPtr(current)
		}
		if len(tiers) > 0 {
			for _, tier := range tiers {
				model.ContextWindows = append(model.ContextWindows, ModelOption{ID: tier, Label: strings.ReplaceAll(tier, "_", " ")})
			}
			model.DefaultContextWindow = stringPtr("default")
		}
		models = append(models, model)
	}
	return models, true
}

func CopilotAutoModel(tr Translate) Model {
	if tr == nil {
		tr = func(s string) string { return s }
	}
	model := newModel("auto", tr("model_option.auto"))
	model.NameI18n = &Translation{Key: "model_option.auto"}
	model.IsDefault = true
	return model
}
