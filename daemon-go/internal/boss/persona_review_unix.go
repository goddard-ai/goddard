//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"strings"
)

func editPersonaDefault(root string, state, op planFields, caller string, now int64) (func() error, error) {
	action, err := continuityObject(op["action"])
	if err != nil {
		return nil, err
	}
	kind, err := continuityRequired[string](action, "type")
	if err != nil {
		return nil, err
	}
	if caller != "" && (kind == "keep" || kind == "adopt" || kind == "chooseEmployeeBase") {
		return nil, errors.New("only the human can decide on persona default updates")
	}
	if kind == "chooseEmployeeBase" {
		if len(action) != 2 {
			return nil, errors.New("invalid employee base selection")
		}
		id, err := continuityUUID(action, "personaId")
		if err != nil {
			return nil, err
		}
		return chooseEmployeeBase(root, state, id)
	}
	for key := range action {
		if key == "type" || key == "role" || key == "markdown" && (kind == "adopt" || kind == "propose") || key == "expectedSaved" && kind == "adopt" {
			continue
		}
		return nil, errors.New("unknown persona default field")
	}
	role, err := continuityRequired[string](action, "role")
	if err != nil {
		return nil, err
	}
	var catalog map[string][]personaRevision
	if json.Unmarshal(personaCatalog, &catalog) != nil || len(catalog[role]) == 0 {
		return nil, errors.New("unknown shipped persona role")
	}
	revisions := catalog[role]
	defaults, err := continuityObject(state["personaDefaults"])
	if err != nil {
		return nil, err
	}
	metadata, err := continuityObject(defaults[role])
	if err != nil {
		return nil, err
	}
	rows, err := continuityArray(state, "personas")
	if err != nil {
		return nil, err
	}
	for i, raw := range rows {
		row, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		id, err := continuityUUID(row, "id")
		if err != nil {
			return nil, err
		}
		assigned, err := personaRole(state, id)
		if err != nil {
			return nil, err
		}
		if assigned != role {
			continue
		}
		saved, err := continuityRequired[string](row, "markdown")
		if err != nil {
			return nil, err
		}
		next, err := reviewPersona(kind, action, metadata, revisions, saved, now)
		if err != nil {
			return nil, err
		}
		if kind == "adopt" || kind == "reset" || kind == "keep" {
			if err = clearDefaultNotice(state, role); err != nil {
				return nil, err
			}
		}
		defaults[role], err = json.Marshal(metadata)
		if err != nil {
			return nil, err
		}
		state["personaDefaults"], err = json.Marshal(defaults)
		if err != nil || next == saved {
			return nil, err
		}
		previous := planFields{"markdown": row["markdown"]}
		row["markdown"], _ = json.Marshal(next)
		rows[i], err = json.Marshal(row)
		if err != nil {
			return nil, err
		}
		state["personas"], err = json.Marshal(rows)
		return personaPublication(root, id, next, previous), err
	}
	return nil, errors.New("canonical persona is missing")
}

func reviewPersona(kind string, action, metadata planFields, revisions []personaRevision, saved string, now int64) (string, error) {
	latest := revisions[len(revisions)-1]
	revision, _ := json.Marshal(latest.Revision)
	switch kind {
	case "dismissProposal":
		delete(metadata, "proposal")
		return saved, nil
	case "keep":
		metadata["reviewedRevision"] = revision
		delete(metadata, "proposal")
		return saved, nil
	case "undo":
		undo, err := continuityObject(metadata["undo"])
		if err != nil {
			return "", errors.New("no persona change to undo")
		}
		applied, err := continuityRequired[string](undo, "appliedMarkdown")
		if err != nil || saved != applied {
			return "", errors.New("instructions were edited after that change")
		}
		old, err := continuityRequired[string](undo, "markdown")
		if err != nil {
			return "", err
		}
		metadata["startingRevision"] = revision
		metadata["reviewedRevision"] = revision
		delete(metadata, "undo")
		return composePersona(revisions, old), nil
	case "reset":
		if saved == latest.Markdown {
			return "", errors.New("already using the latest default instructions")
		}
	case "adopt", "propose":
	default:
		return "", errors.New("unsupported persona default action")
	}
	next := latest.Markdown
	if kind != "reset" {
		text, err := continuityRequired[string](action, "markdown")
		if err != nil {
			return "", err
		}
		if len(text) > maxBossFileBytes {
			return "", errors.New("persona is too large")
		}
		if kind == "propose" {
			if strings.TrimSpace(text) == "" {
				return "", errors.New("a proposal needs instructions")
			}
			metadata["proposal"], err = json.Marshal(map[string]any{"markdown": text, "baselineMarkdown": saved, "targetRevision": latest.Revision, "createdAt": now})
			return saved, err
		}
		if continuityPresent(action["expectedSaved"]) {
			expected, err := continuityRequired[string](action, "expectedSaved")
			if err != nil || expected != saved {
				return "", errors.New("instructions changed since review")
			}
		}
		if continuityPresent(metadata["proposal"]) {
			proposal, err := continuityObject(metadata["proposal"])
			if err != nil {
				return "", err
			}
			baseline, err := continuityRequired[string](proposal, "baselineMarkdown")
			if err != nil || baseline != saved {
				return "", errors.New("persona proposal is stale")
			}
		}
		next = composePersona(revisions, text)
	}
	undo := planFields{}
	undo["markdown"], _ = json.Marshal(saved)
	undo["appliedMarkdown"], _ = json.Marshal(next)
	for _, key := range []string{"startingRevision", "reviewedRevision"} {
		if continuityPresent(metadata[key]) {
			undo[key] = metadata[key]
		}
		metadata[key] = revision
	}
	delete(metadata, "proposal")
	var err error
	metadata["undo"], err = json.Marshal(undo)
	return next, err
}

func chooseEmployeeBase(root string, state planFields, id string) (func() error, error) {
	role, err := personaRole(state, id)
	if err != nil {
		return nil, err
	}
	if role != "" && role != "employee" {
		return nil, errors.New("a shipped specialist or Boss persona cannot be the Employee base")
	}
	rows, err := continuityArray(state, "personas")
	if err != nil {
		return nil, err
	}
	for i, raw := range rows {
		row, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		current, err := continuityUUID(row, "id")
		if err != nil {
			return nil, err
		}
		if current != id {
			continue
		}
		saved, err := continuityRequired[string](row, "markdown")
		if err != nil {
			return nil, err
		}
		var catalog map[string][]personaRevision
		if err = json.Unmarshal(personaCatalog, &catalog); err != nil {
			return nil, err
		}
		revisions := catalog["employee"]
		if len(revisions) == 0 {
			return nil, errors.New("missing Employee instructions")
		}
		latest := revisions[len(revisions)-1]
		defaults, err := continuityObject(state["personaDefaults"])
		if err != nil {
			return nil, err
		}
		meta, err := continuityObject(defaults["employee"])
		if err != nil {
			return nil, err
		}
		var seen uint32
		if meta["seenRevision"] != nil {
			if err = json.Unmarshal(meta["seenRevision"], &seen); err != nil {
				return nil, err
			}
		}
		state["employeePersonaId"], _ = json.Marshal(id)
		if seen > latest.Revision {
			return nil, nil
		}
		revision, _ := json.Marshal(latest.Revision)
		for _, key := range []string{"seenRevision", "startingRevision", "reviewedRevision"} {
			meta[key] = revision
		}
		defaults["employee"], err = json.Marshal(meta)
		if err != nil {
			return nil, err
		}
		state["personaDefaults"], err = json.Marshal(defaults)
		if err != nil {
			return nil, err
		}
		next := composePersona(revisions, saved)
		if saved != next || seen != 0 && seen < latest.Revision {
			if err = clearDefaultNotice(state, "employee"); err != nil {
				return nil, err
			}
			notice := planFields{}
			if continuityPresent(state["personaDefaultNotice"]) {
				notice, err = continuityObject(state["personaDefaultNotice"])
				if err != nil {
					return nil, err
				}
			}
			updates, err := continuityArray(notice, "updates")
			if err != nil {
				return nil, err
			}
			entry, _ := json.Marshal(map[string]any{"role": "employee", "revision": latest.Revision, "adopted": true, "customized": next != latest.Markdown})
			notice["updates"], err = json.Marshal(append(updates, entry))
			if err != nil {
				return nil, err
			}
			notice["delivered"] = json.RawMessage("false")
			state["personaDefaultNotice"], err = json.Marshal(notice)
			if err != nil {
				return nil, err
			}
		}
		if saved == next {
			return nil, nil
		}
		previous := planFields{"markdown": row["markdown"]}
		row["markdown"], _ = json.Marshal(next)
		rows[i], err = json.Marshal(row)
		if err != nil {
			return nil, err
		}
		state["personas"], err = json.Marshal(rows)
		return personaPublication(root, id, next, previous), err
	}
	return nil, errors.New("unknown persona")
}
