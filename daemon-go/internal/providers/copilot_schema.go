package providers

import (
	"bytes"
	"encoding/json"
)

// These schemas mirror the pinned Copilot SDK's ModelList wire types. The SDK
// deserializes a complete list before it projects any rows, so even metadata
// that Goddard does not display can invalidate the response.
type copilotField struct {
	name, kind string
	required   bool
}
type copilotSchema []copilotField

var copilotSchemas = map[string]copilotSchema{
	"list":         {{"models", "model[]", true}},
	"model":        {{"billing", "billing", false}, {"capabilities", "capabilities", true}, {"defaultReasoningEffort", "string", false}, {"id", "string", true}, {"infoMessages", "message[]", false}, {"metadata", "map", false}, {"modelPickerCategory", "string", false}, {"modelPickerPriceCategory", "string", false}, {"name", "string", true}, {"policy", "policy", false}, {"supportedContextTiers", "string[]", false}, {"supportedReasoningEfforts", "string[]", false}, {"warningMessages", "message[]", false}, {"warningText", "warning", false}},
	"billing":      {{"discountPercent", "i32", false}, {"multiplier", "float", false}, {"promo", "promo", false}, {"tokenPrices", "prices", false}},
	"promo":        {{"discountPercent", "float", false}, {"endsAt", "string", false}, {"id", "string", false}, {"message", "string", false}, {"showBanner", "bool", false}},
	"prices":       {{"batchSize", "i64", false}, {"cachePrice", "float", false}, {"cacheReadPrice", "float", false}, {"cacheWrite1hPrice", "float", false}, {"cacheWritePrice", "float", false}, {"contextMax", "i64", false}, {"inputPrice", "float", false}, {"longContext", "longPrices", false}, {"maxPromptTokens", "i64", false}, {"outputPrice", "float", false}},
	"longPrices":   {{"cachePrice", "float", false}, {"cacheReadPrice", "float", false}, {"cacheWrite1hPrice", "float", false}, {"cacheWritePrice", "float", false}, {"contextMax", "i64", false}, {"inputPrice", "float", false}, {"maxPromptTokens", "i64", false}, {"outputPrice", "float", false}},
	"capabilities": {{"limits", "limits", false}, {"supports", "supports", false}},
	"limits":       {{"max_context_window_tokens", "i64", false}, {"max_output_tokens", "i64", false}, {"max_prompt_tokens", "i64", false}, {"vision", "vision", false}},
	"vision":       {{"max_prompt_image_size", "i64", true}, {"max_prompt_images", "i64", true}, {"supported_media_types", "string[]", true}},
	"supports":     {{"adaptive_thinking", "string", false}, {"reasoningEffort", "bool", false}, {"vision", "bool", false}},
	"message":      {{"code", "string", true}, {"message", "string", true}},
	"policy":       {{"state", "string", true}, {"terms", "string", false}},
	"warning":      {{"dataRetention", "string", false}},
}

func copilotObject(raw json.RawMessage, schema copilotSchema) (map[string]json.RawMessage, bool) {
	raw = bytes.TrimSpace(raw)
	if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		return nil, false
	}
	if raw[0] == '[' {
		var values []json.RawMessage
		if json.Unmarshal(raw, &values) != nil || len(values) != len(schema) {
			return nil, false
		}
		result := make(map[string]json.RawMessage, len(values))
		for i, value := range values {
			result[schema[i].name] = value
		}
		return result, true
	}
	if raw[0] != '{' {
		return nil, false
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil || fields == nil {
		return nil, false
	}
	return fields, true
}

func copilotValidate(raw json.RawMessage, kind string) bool {
	if schema, ok := copilotSchemas[kind]; ok {
		fields, valid := copilotObject(raw, schema)
		if !valid {
			return false
		}
		for _, field := range schema {
			value, exists := fields[field.name]
			if !exists || nullValue(value) {
				if field.required {
					return false
				}
				continue
			}
			if !copilotValidate(value, field.kind) {
				return false
			}
		}
		return true
	}
	if len(kind) > 2 && kind[len(kind)-2:] == "[]" {
		var values []json.RawMessage
		if json.Unmarshal(raw, &values) != nil || values == nil {
			return false
		}
		for _, value := range values {
			if nullValue(value) || !copilotValidate(value, kind[:len(kind)-2]) {
				return false
			}
		}
		return true
	}
	switch kind {
	case "string":
		var v string
		return json.Unmarshal(raw, &v) == nil
	case "bool":
		var v bool
		return json.Unmarshal(raw, &v) == nil
	case "i32":
		var v int32
		return json.Unmarshal(raw, &v) == nil
	case "i64":
		var v int64
		return json.Unmarshal(raw, &v) == nil
	case "float":
		var v float64
		return json.Unmarshal(raw, &v) == nil
	case "map":
		var v map[string]json.RawMessage
		return json.Unmarshal(raw, &v) == nil && v != nil
	}
	return false
}
