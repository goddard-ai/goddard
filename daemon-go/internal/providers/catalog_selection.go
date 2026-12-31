package providers

import (
	"errors"
	"slices"
	"strings"
)

// CatalogSelection matches the stored model spelling before considering
// packed suffixes. A longer advertised prefix takes precedence.
func CatalogSelection(models []Model, provider, requested string) *Model {
	model, _ := catalogMatch(models, provider, requested)
	return model
}

func catalogMatch(models []Model, provider, requested string) (*Model, string) {
	if len(models) == 0 {
		return nil, ""
	}
	if requested == "" {
		for i := range models {
			if models[i].IsDefault {
				return &models[i], ""
			}
		}
		return &models[0], ""
	}
	aliases := []string{requested}
	if provider == "cursor" {
		if rest, ok := strings.CutPrefix(requested, "cursor-"); ok {
			aliases = append(aliases, rest)
		}
		switch requested {
		case "auto":
			aliases = append(aliases, "default")
		case "default":
			aliases = append(aliases, "auto")
		}
		if rest, ok := strings.CutPrefix(requested, "claude-"); ok {
			version, rest, _ := strings.Cut(rest, "-")
			family, suffix, _ := strings.Cut(rest, "-")
			switch family {
			case "opus", "sonnet", "haiku":
				alias := "claude-" + family + "-" + strings.ReplaceAll(version, ".", "-")
				if suffix != "" {
					alias += "-" + suffix
				}
				aliases = append(aliases, alias)
			}
		}
	}
	var best *Model
	var suffix string
	for _, alias := range aliases {
		for i := range models {
			id := models[i].ID
			if id == alias {
				return &models[i], ""
			}
			if strings.HasPrefix(alias, id+"-") && (best == nil || len(best.ID) <= len(id)) {
				best = &models[i]
				suffix = alias[len(id)+1:]
			}
		}
	}
	return best, suffix
}

// EmployeeModel validates an explicit model edit against the provider catalog.
// An explicit default overrides a packed effort such as "-extra-high".
func EmployeeModel(models []Model, provider, requested string, effort *string) (string, *string, error) {
	selected, suffix := catalogMatch(models, provider, requested)
	if requested == "" || selected == nil {
		return "", nil, errors.New("model is not listed for the provider")
	}
	if effort != nil && *effort != "default" {
		for _, option := range selected.ReasoningEfforts {
			if option.ID == *effort {
				return selected.ID, effort, nil
			}
		}
		return "", nil, errors.New("reasoning effort is not supported by model")
	}
	if effort == nil && suffix != "" {
		tokens := strings.Split(suffix, "-")
		if strings.Contains(suffix, "extra-high") || slices.Contains(tokens, "xhigh") {
			for _, option := range selected.ReasoningEfforts {
				if option.ID == "xhigh" {
					return selected.ID, &option.ID, nil
				}
			}
		}
		for _, option := range selected.ReasoningEfforts {
			if slices.Contains(tokens, option.ID) {
				return selected.ID, &option.ID, nil
			}
		}
	}
	fallback := selected.DefaultReasoningEffort
	if fallback == nil && len(selected.ReasoningEfforts) > 0 {
		fallback = &selected.ReasoningEfforts[0].ID
	}
	return selected.ID, fallback, nil
}
