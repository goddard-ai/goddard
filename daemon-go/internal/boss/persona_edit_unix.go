//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
	"golang.org/x/sys/unix"
)

// Keep the Markdown on disk, as the Rust service does. Only the unreferenced
// custom record leaves the roster.
func deletePersona(state, op planFields) error {
	id, err := continuityUUID(op, "personaId")
	if err != nil {
		return err
	}
	role, err := personaRole(state, id)
	if err != nil {
		return err
	}
	if role != "" {
		return errors.New("shipped persona defaults cannot be deleted; edit or reset the default instead")
	}
	for _, key := range []string{"employees", "retiredEmployees"} {
		employees, err := continuityArray(state, key)
		if err != nil {
			return err
		}
		for _, raw := range employees {
			employee, err := continuityObject(raw)
			if err != nil {
				return err
			}
			assigned, err := continuityUUID(employee, "personaId")
			if err != nil {
				return err
			}
			if assigned == id {
				return errors.New("persona is referenced by a current or retired employee; keep it to preserve assignment history")
			}
		}
	}
	personas, err := continuityArray(state, "personas")
	if err != nil {
		return err
	}
	for i, raw := range personas {
		persona, err := continuityObject(raw)
		if err != nil {
			return err
		}
		current, err := continuityUUID(persona, "id")
		if err != nil {
			return err
		}
		if current == id {
			state["personas"], err = json.Marshal(append(personas[:i], personas[i+1:]...))
			return err
		}
	}
	return errors.New("persona not found")
}

// Return a publication callback so invalid edits and failed revision checks
// cannot change the file. Run it while the roster lease is held.
func upsertPersona(root string, state, op planFields) (func() error, error) {
	input, err := continuityObject(op["persona"])
	if err != nil {
		return nil, err
	}
	id, err := continuityUUID(input, "id")
	if err != nil {
		return nil, err
	}
	if id == "00000000-0000-0000-0000-000000000000" {
		id, err = wireuuid.New()
		if err != nil {
			return nil, err
		}
	}
	name, err := continuityRequired[string](input, "name")
	name = strings.TrimSpace(name)
	if err != nil || name == "" || utf8.RuneCountInString(name) > 100 {
		return nil, errors.New("name must contain 1–100 characters")
	}
	markdown, err := continuityRequired[string](input, "markdown")
	if err != nil {
		return nil, err
	}
	if len(markdown) > maxBossFileBytes {
		return nil, errors.New("persona is too large")
	}
	if legacy, ok := input["knowledgeFiles"]; ok {
		if input["pinnedFiles"] != nil {
			return nil, errors.New("duplicate pinned files")
		}
		input["pinnedFiles"] = legacy
	}
	pins, err := personaStrings(input, "pinnedFiles")
	if err != nil {
		return nil, err
	}
	for _, pin := range pins {
		if err = validatePersonaPin(root, pin); err != nil {
			return nil, err
		}
	}
	permissions, err := personaPermissions(root, input["permissions"])
	if err != nil {
		return nil, err
	}
	personas, err := continuityArray(state, "personas")
	if err != nil {
		return nil, err
	}
	index := -1
	var previous planFields
	for i, raw := range personas {
		row, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		other, err := continuityUUID(row, "id")
		if err != nil {
			return nil, err
		}
		if other == id {
			if index != -1 {
				return nil, errors.New("duplicate persona id")
			}
			index, previous = i, row
			continue
		}
		used, err := continuityRequired[string](row, "name")
		if err != nil {
			return nil, err
		}
		if strings.ToLower(strings.TrimSpace(used)) == strings.ToLower(name) {
			return nil, errors.New("persona name is already used")
		}
	}
	role, err := personaRole(state, id)
	if err != nil {
		return nil, err
	}
	if role != "" {
		markdown, err = refreshPersonaDefault(state, role, markdown)
		if err != nil {
			return nil, err
		}
	}
	record := planFields{"defaultPurpose": json.RawMessage("null")}
	for _, key := range []string{"icon", "defaultPurpose"} {
		raw, ok := input[key]
		if !ok {
			raw = previous[key]
		}
		if !continuityPresent(raw) {
			continue
		}
		var value string
		if json.Unmarshal(raw, &value) != nil {
			return nil, errors.New("invalid persona " + key)
		}
		if key == "icon" && !storage.ValidEmployeeIcon(value) {
			return nil, errors.New("persona icon is not in the employee icon set")
		}
		if key == "defaultPurpose" && value != "building" && value != "helping" {
			return nil, errors.New("invalid default purpose")
		}
		record[key] = raw
	}
	record["id"], _ = json.Marshal(id)
	record["name"], _ = json.Marshal(name)
	record["markdown"], _ = json.Marshal(markdown)
	record["pinnedFiles"], _ = json.Marshal(pins)
	record["permissions"], err = json.Marshal(permissions)
	if err != nil {
		return nil, err
	}
	encoded, err := json.Marshal(record)
	if err != nil {
		return nil, err
	}
	if index < 0 {
		personas = append(personas, encoded)
	} else {
		personas[index] = encoded
	}
	state["personas"], err = json.Marshal(personas)
	if err != nil {
		return nil, err
	}
	return personaPublication(root, id, markdown, previous), nil
}

func personaPublication(root, id, markdown string, previous planFields) func() error {
	return func() error {
		parent, err := bossDirectory(root, "boss/files/personas/"+id, true)
		if err != nil {
			return err
		}
		defer parent.Close()
		fd := int(parent.Fd())
		const file = "PERSONA.md"
		content, err := readBossFile(fd, file)
		if errors.Is(err, unix.ENOENT) {
			return publishBossFile(fd, file, markdown, false)
		}
		if err != nil {
			return err
		}
		if content == markdown {
			return nil
		}
		old, err := continuityRequired[string](previous, "markdown")
		if err != nil || old != content {
			return errors.New("persona Markdown changed outside Boss")
		}
		return publishBossFile(fd, file, markdown, true)
	}
}
