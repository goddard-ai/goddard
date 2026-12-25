// Package localization provides the daemon's embedded translation catalog.
package localization

import (
	_ "embed"
	"encoding/json"
	"sort"
	"strings"
)

//go:generate bun run generate.ts

//go:embed catalog.json
var catalogJSON []byte

var catalog = loadCatalog()

func loadCatalog() map[string]string {
	var data struct {
		Entries map[string]string `json:"entries"`
	}
	if err := json.Unmarshal(catalogJSON, &data); err != nil || data.Entries == nil {
		panic("invalid embedded daemon localization catalog")
	}
	return data.Entries
}

// Translate follows the Rust daemon's default English locale and returns the
// key itself when it is absent from the shared catalog.
func Translate(key string) string {
	if value, ok := catalog[key]; ok {
		return value
	}
	return key
}

// Render matches WireTranslation::render, including ordered substitutions.
func Render(key string, args map[string]string) string {
	result := Translate(key)
	names := make([]string, 0, len(args))
	for name := range args {
		names = append(names, name)
	}
	sort.Strings(names)
	for _, name := range names {
		result = strings.ReplaceAll(result, "%{"+name+"}", args[name])
	}
	return result
}
