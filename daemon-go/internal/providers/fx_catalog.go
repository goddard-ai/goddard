package providers

import (
	"encoding/json"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// ValidCatalogJSON matches the UTF-8 and surrogate constraints of serde_json.
func ValidCatalogJSON(data []byte) bool {
	return utf8.Valid(data) && json.Valid(data) && wirejson.ValidSurrogates(data)
}

// ParseFxModels reads Fx's model list and optional status response. Invalid or
// absent status leaves every model unselected, just like the Rust provider.
func ParseFxModels(catalog, status []byte) []Model {
	if !ValidCatalogJSON(catalog) {
		return nil
	}
	var value map[string]json.RawMessage
	if json.Unmarshal(catalog, &value) != nil {
		return nil
	}
	var ids []any
	if json.Unmarshal(value["ids"], &ids) != nil {
		return nil
	}
	var selected string
	if ValidCatalogJSON(status) {
		var state map[string]json.RawMessage
		if json.Unmarshal(status, &state) == nil {
			_ = json.Unmarshal(state["model"], &selected)
			selected = strings.TrimSpace(selected)
		}
	}
	models := make([]Model, 0, len(ids))
	for _, raw := range ids {
		id, ok := raw.(string)
		if !ok {
			continue
		}
		id = strings.TrimSpace(id)
		if id == "" {
			continue
		}
		provider, modelID, found := strings.Cut(id, "/")
		if !found {
			modelID = id
		}
		model := newModel(id, displaySlug(modelID))
		if found && provider != "" {
			model.SubProvider = stringPtr(displaySlug(provider))
		}
		model.IsDefault = selected != "" && selected == id
		models = append(models, model)
	}
	return models
}
