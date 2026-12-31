package providers

import "strings"

// CatalogSelection matches the stored model spelling before considering
// packed suffixes. A longer advertised prefix takes precedence.
func CatalogSelection(models []Model, provider, requested string) *Model {
	if len(models) == 0 {
		return nil
	}
	if requested == "" {
		for i := range models {
			if models[i].IsDefault {
				return &models[i]
			}
		}
		return &models[0]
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
	for _, alias := range aliases {
		for i := range models {
			id := models[i].ID
			if id == alias {
				return &models[i]
			}
			if strings.HasPrefix(alias, id+"-") && (best == nil || len(best.ID) <= len(id)) {
				best = &models[i]
			}
		}
	}
	return best
}
