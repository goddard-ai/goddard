package storage

import (
	"errors"
	"strings"
)

type codexDiffLine struct {
	marker byte
	text   string
}

// codexReplacementDiff preserves the Rust line diff when the longest common
// subsequence is unambiguous. Ambiguous or oversized inputs stay fenced until
// their exact provider-compatible tie breaking is implemented.
func codexReplacementDiff(old, new string) (string, uint64, uint64, bool, error) {
	if old == new {
		return "", 0, 0, false, nil
	}
	a, b := codexDiffLines(old), codexDiffLines(new)
	{
		oldCounts, newCounts := map[string]int{}, map[string]int{}
		for _, line := range a {
			oldCounts[line]++
		}
		for _, line := range b {
			newCounts[line]++
		}
		for line, count := range oldCounts {
			if newCounts[line] > 0 && (count > 1 || newCounts[line] > 1) {
				return "", 0, 0, false, errors.New("ambiguous repeated Codex replacement lines")
			}
		}
	}
	if len(a) > 0 && len(b) > 1_000_000/len(a) {
		return "", 0, 0, false, errors.New("Codex replacement diff exceeds supported size")
	}
	width := len(b) + 1
	dp := make([]int, (len(a)+1)*width)
	for i := len(a) - 1; i >= 0; i-- {
		for j := len(b) - 1; j >= 0; j-- {
			if a[i] == b[j] {
				dp[i*width+j] = 1 + dp[(i+1)*width+j+1]
			} else {
				x, y := dp[(i+1)*width+j], dp[i*width+j+1]
				if x > y {
					dp[i*width+j] = x
				} else {
					dp[i*width+j] = y
				}
			}
		}
	}
	var lines []codexDiffLine
	var add, del uint64
	for i, j := 0, 0; i < len(a) || j < len(b); {
		if i < len(a) && j < len(b) && a[i] == b[j] {
			lines = append(lines, codexDiffLine{' ', a[i]})
			i++
			j++
			continue
		}
		if i < len(a) && j < len(b) {
			x, y := dp[(i+1)*width+j], dp[i*width+j+1]
			if x == y && x > 0 {
				oldCanMatch, newCanMatch := false, false
				for _, v := range b[j:] {
					if v == a[i] {
						oldCanMatch = true
						break
					}
				}
				for _, v := range a[i:] {
					if v == b[j] {
						newCanMatch = true
						break
					}
				}
				if oldCanMatch || newCanMatch {
					return "", 0, 0, false, errors.New("ambiguous Codex replacement diff")
				}
			}
			if x >= y {
				lines = append(lines, codexDiffLine{'-', a[i]})
				del++
				i++
			} else {
				lines = append(lines, codexDiffLine{'+', b[j]})
				add++
				j++
			}
		} else if i < len(a) {
			lines = append(lines, codexDiffLine{'-', a[i]})
			del++
			i++
		} else {
			lines = append(lines, codexDiffLine{'+', b[j]})
			add++
			j++
		}
	}
	// Rust groups neighboring changes with three lines of shared context.
	type span struct{ start, end int }
	var spans []span
	for i := 0; i < len(lines); i++ {
		if lines[i].marker == ' ' {
			continue
		}
		start, end := i-3, i+4
		if start < 0 {
			start = 0
		}
		if end > len(lines) {
			end = len(lines)
		}
		if len(spans) > 0 && start <= spans[len(spans)-1].end {
			if end > spans[len(spans)-1].end {
				spans[len(spans)-1].end = end
			}
		} else {
			spans = append(spans, span{start, end})
		}
	}
	var text strings.Builder
	rendered := 0
	for _, group := range spans {
		if rendered < 1000 {
			text.WriteString("@@\n")
		}
		for _, line := range lines[group.start:group.end] {
			if rendered < 1000 {
				text.WriteByte(line.marker)
				text.WriteString(line.text)
				text.WriteByte('\n')
				rendered++
			}
		}
	}
	return text.String(), add, del, text.Len() > 0, nil
}

func codexEditsDiff(edits []any) (string, uint64, uint64, bool, error) {
	var text strings.Builder
	var additions, deletions uint64
	rendered := 0
	for _, raw := range edits {
		edit, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		old, oldOK := firstString(edit, "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text")
		newText, newOK := firstString(edit, "newString", "new_string", "newStr", "new_str", "newText", "new_text")
		if !oldOK || !newOK {
			continue
		}
		body, add, del, present, err := codexReplacementDiff(old, newText)
		if err != nil {
			return "", 0, 0, false, err
		}
		additions += add
		deletions += del
		if present && rendered < 1000 {
			text.WriteString(body)
			rendered += len(codexDiffLines(body))
		}
	}
	return text.String(), additions, deletions, text.Len() > 0, nil
}
