//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"strings"
)

// InspectPersonaDefaults is a read-only projection of an owner-authorized snapshot.
func InspectPersonaDefaults(raw json.RawMessage) (any, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	rows, err := continuityArray(state, "personas")
	if err != nil {
		return nil, err
	}
	type persona struct{ ID, Name, Markdown string }
	byRole := map[string]persona{}
	for _, data := range rows {
		var p persona
		if err = json.Unmarshal(data, &p); err != nil {
			return nil, err
		}
		role, err := personaRole(state, p.ID)
		if err != nil {
			return nil, err
		}
		if role != "" {
			byRole[role] = p
		}
	}
	var catalog map[string][]personaRevision
	if err = json.Unmarshal(personaCatalog, &catalog); err != nil {
		return nil, err
	}
	defaults, err := continuityObject(state["personaDefaults"])
	if err != nil {
		return nil, err
	}
	var notice struct {
		Updates []struct {
			Role    string
			Adopted bool
		}
	}
	if continuityPresent(state["personaDefaultNotice"]) {
		if err = json.Unmarshal(state["personaDefaultNotice"], &notice); err != nil {
			return nil, err
		}
	}
	var results []map[string]any
	for _, role := range []string{"boss", "employee", "researcher", "featureDeveloper", "bugInvestigator", "verifier"} {
		revisions := catalog[role]
		if len(revisions) == 0 {
			return nil, errors.New("missing shipped persona revision")
		}
		latest := revisions[len(revisions)-1]
		var meta struct {
			StartingRevision, ReviewedRevision *uint32
			SeenRevision                       uint32
			Undo, Proposal                     json.RawMessage
		}
		if continuityPresent(defaults[role]) {
			if err = json.Unmarshal(defaults[role], &meta); err != nil {
				return nil, err
			}
		}
		p, found := byRole[role]
		info := map[string]any{
			"role": role, "usingLatest": found && p.Markdown == latest.Markdown,
			"shippedRevision": latest.Revision, "shippedMarkdown": latest.Markdown, "seenRevision": meta.SeenRevision,
			"untouched": false, "updatePending": false, "proposalStale": false, "undoApplies": false,
		}
		for _, u := range notice.Updates {
			if role == u.Role && !u.Adopted {
				info["updatePending"] = true
			}
		}
		if meta.ReviewedRevision != nil {
			info["reviewedRevision"] = *meta.ReviewedRevision
		}
		if found {
			info["personaId"], info["name"], info["savedMarkdown"] = p.ID, p.Name, p.Markdown
			if p.Markdown != latest.Markdown {
				info["savedDiff"] = personaDiff(p.Markdown, latest.Markdown)
			}
			custom := personaCustomization(revisions, p.Markdown)
			if strings.TrimSpace(custom) != "" {
				info["customization"] = custom
			}
		}
		for _, entry := range revisions {
			if found && entry.Markdown == p.Markdown {
				info["untouched"] = true
				info["startingRevision"] = entry.Revision
			}
		}
		for _, entry := range revisions {
			if meta.StartingRevision != nil && entry.Revision == *meta.StartingRevision {
				info["startingRevision"], info["startingMarkdown"] = entry.Revision, entry.Markdown
				if entry.Markdown != latest.Markdown {
					info["shippedDiff"] = personaDiff(entry.Markdown, latest.Markdown)
				}
			}
		}
		if continuityPresent(meta.Undo) {
			var undo struct{ AppliedMarkdown string }
			if err = json.Unmarshal(meta.Undo, &undo); err != nil {
				return nil, err
			}
			info["undo"], info["undoApplies"] = meta.Undo, found && p.Markdown == undo.AppliedMarkdown
		}
		if continuityPresent(meta.Proposal) {
			var proposal struct{ BaselineMarkdown string }
			if err = json.Unmarshal(meta.Proposal, &proposal); err != nil {
				return nil, err
			}
			info["proposal"], info["proposalStale"] = meta.Proposal, !found || p.Markdown != proposal.BaselineMarkdown
		}
		results = append(results, info)
	}
	return map[string]any{"type": "personaDefaults", "defaults": results}, nil
}

// The right side is always a short shipped instruction document. Keep the
// longest common subsequence table proportional to saved lines times that
// fixed catalog length, and emit hunks with three lines of context.
func personaDiff(saved, shipped string) string {
	lines := func(text string) []string {
		if text == "" {
			return nil
		}
		return strings.Split(strings.TrimSuffix(strings.ReplaceAll(text, "\r\n", "\n"), "\n"), "\n")
	}
	a, b := lines(saved), lines(shipped)
	width := len(b) + 1
	lengths := make([]uint16, (len(a)+1)*width)
	for i := len(a) - 1; i >= 0; i-- {
		for j := len(b) - 1; j >= 0; j-- {
			k := i*width + j
			if a[i] == b[j] {
				lengths[k] = 1 + lengths[k+width+1]
			} else {
				lengths[k] = max(lengths[k+width], lengths[k+1])
			}
		}
	}
	var out strings.Builder
	i, j, last := 0, 0, -1
	emit := func(prefix byte, line string) { out.WriteByte(prefix); out.WriteString(line); out.WriteByte('\n') }
	for i < len(a) || j < len(b) {
		if i < len(a) && j < len(b) && a[i] == b[j] {
			i++
			j++
			continue
		}
		if last < 0 || i-last > 6 {
			if last >= 0 {
				for _, line := range a[last : last+3] {
					emit(' ', line)
				}
			}
			out.WriteString("@@\n")
			last = max(0, i-3)
		}
		for _, line := range a[last:i] {
			emit(' ', line)
		}
		k := i*width + j
		if j == len(b) || i < len(a) && lengths[k+width] >= lengths[k+1] {
			emit('-', a[i])
			i++
		} else {
			emit('+', b[j])
			j++
		}
		last = i
	}
	if last >= 0 {
		for _, line := range a[last:min(last+3, len(a))] {
			emit(' ', line)
		}
	}
	return out.String()
}
