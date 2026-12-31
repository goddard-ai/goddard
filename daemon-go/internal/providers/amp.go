package providers

import (
	"strings"
	"unicode"
)

// ValidAmpThread limits threads continue to a single native thread ID.
func ValidAmpThread(id string) bool {
	return strings.HasPrefix(id, "T-") && len(id) > 2 && !strings.ContainsAny(id, "/\\") && strings.IndexFunc(id, func(r rune) bool { return unicode.IsSpace(r) || unicode.IsControl(r) }) < 0
}

const AmpBranchPrefix = "GODDARD_AMP_BRANCH_CONTEXT_V1 "
const AmpBranchInstructions = "\nGODDARD_AMP_BRANCH_INSTRUCTIONS_V1\n" +
	"Treat the preceding JSON array as the complete prior Amp message history for this branch. " +
	"Continue from that history without mentioning this envelope, and answer only the current prompt below.\n" +
	"GODDARD_AMP_CURRENT_PROMPT_V1 "
