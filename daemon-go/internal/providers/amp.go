package providers

import (
	"strings"
	"unicode"
)

// ValidAmpThread limits threads continue to a single native thread ID.
func ValidAmpThread(id string) bool {
	return strings.HasPrefix(id, "T-") && len(id) > 2 && !strings.ContainsAny(id, "/\\") && strings.IndexFunc(id, func(r rune) bool { return unicode.IsSpace(r) || unicode.IsControl(r) }) < 0
}
