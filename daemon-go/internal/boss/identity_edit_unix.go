//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func editIdentity(state, op planFields, kind, caller string) error {
	var session, key, value string
	var err error
	if kind == "renameEmployee" || kind == "setEmployeeIcon" || continuityPresent(op["sessionId"]) {
		session, err = continuityUUID(op, "sessionId")
		if err != nil {
			return err
		}
	}
	switch kind {
	case "rename", "renameEmployee":
		key = "name"
		value, err = continuityRequired[string](op, "name")
		if err != nil || utf8.RuneCountInString(value) > 100 || strings.TrimSpace(value) == "" {
			return errors.New("name must contain 1–100 characters")
		}
		value = strings.TrimSpace(value)
		if kind == "renameEmployee" {
			if err = validateEnqueueName(state, value); err != nil {
				return err
			}
		} else if err = validateBossName(state, value); err != nil {
			return err
		}
	case "setEmployeeIcon":
		if continuityPresent(op["icon"]) {
			value, err = continuityRequired[string](op, "icon")
			if err != nil || !storage.ValidEmployeeIcon(value) {
				return errors.New("icon is not in the employee icon set")
			}
		}
	case "regenerateAvatar":
		key = "avatarSeed"
		value, err = wireuuid.New()
		if err != nil {
			return err
		}
		if session != "" && continuityPresent(state["sessionId"]) {
			boss, err := continuityUUID(state, "sessionId")
			if err != nil {
				return err
			}
			if session == boss {
				session = ""
			}
		}
	case "setAvatarStyle":
		if caller != "" {
			return errors.New("only a human can select avatar styles")
		}
		key = "avatarStyle"
		value, err = continuityRequired[string](op, key)
		if err != nil {
			return err
		}
		switch value {
		case "blobby", "dylan", "funEmoji":
			value = "gaze"
		case "diceBear", "gaze", "lineFace", "agentAvatars", "avvvatars", "mascots":
		default:
			return errors.New("unknown avatar style")
		}
		session = ""
	default:
		return errors.New("unknown identity operation")
	}
	update := func(record planFields) error {
		if kind == "setEmployeeIcon" {
			if value == "" {
				delete(record, "icon")
			} else {
				record["icon"] = op["icon"]
			}
			return nil
		}
		identity, err := continuityObject(record["identity"])
		if err != nil {
			return err
		}
		identity[key], _ = json.Marshal(value)
		record["identity"], err = json.Marshal(identity)
		return err
	}
	global := kind == "setAvatarStyle"
	if session == "" {
		if err = update(state); err != nil || !global {
			return err
		}
	}
	return updateRosterEmployees(state, session, global, update)
}

// An empty session applies a global avatar change. A targeted edit searches
// active employees first and only includes retired employees when requested.
func updateRosterEmployees(state planFields, session string, includeRetired bool, update func(planFields) error) error {
	global := session == ""
	for _, key := range []string{"employees", "retiredEmployees"} {
		if !includeRetired && key == "retiredEmployees" {
			break
		}
		rows, err := continuityArray(state, key)
		if err != nil {
			return err
		}
		if len(rows) == 0 {
			continue
		}
		found := false
		for i, raw := range rows {
			row, err := continuityObject(raw)
			if err != nil {
				return err
			}
			if !global {
				id, err := continuityUUID(row, "sessionId")
				if err != nil {
					return err
				}
				if id != session {
					continue
				}
				if found {
					return errors.New("ambiguous employee identity")
				}
			}
			if err = update(row); err != nil {
				return err
			}
			rows[i], err = json.Marshal(row)
			if err != nil {
				return err
			}
			found = true
		}
		if found {
			state[key], err = json.Marshal(rows)
			if err != nil || !global {
				return err
			}
		}
	}
	if !global {
		if includeRetired {
			return errors.New("unknown employee")
		}
		return errors.New("not a Boss employee")
	}
	return nil
}

func validateBossName(state planFields, name string) error {
	type record struct{ Identity struct{ Name string } }
	name = strings.ToLower(name)
	for _, key := range []string{"counsel", "employees", "retiredEmployees"} {
		if !continuityPresent(state[key]) {
			continue
		}
		var rows []record
		if key == "counsel" {
			rows = make([]record, 1)
			if err := json.Unmarshal(state[key], &rows[0]); err != nil {
				return err
			}
		} else if err := json.Unmarshal(state[key], &rows); err != nil {
			return err
		}
		for _, r := range rows {
			if strings.ToLower(strings.TrimSpace(r.Identity.Name)) == name {
				return errors.New("name is already used by Counsel or an employee")
			}
		}
	}
	return nil
}
