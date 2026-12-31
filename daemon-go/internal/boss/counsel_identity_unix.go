//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func editCounselIdentity(state planFields, raw json.RawMessage, caller string) error {
	if caller != "" {
		return errors.New("only the human can change Counsel's identity")
	}
	action, err := continuityObject(raw)
	if err != nil {
		return err
	}
	kind, err := continuityRequired[string](action, "type")
	if err != nil {
		return err
	}
	if kind != "rename" && kind != "regenerateAvatar" {
		return errors.New("unknown Counsel identity action")
	}
	return updateCounselIdentity(state, action, kind, "")
}

func updateCounselIdentity(state, action planFields, kind, task string) error {
	counsel, err := counselFields(state)
	if err != nil {
		return err
	}
	var roster struct {
		Identity                    EmployeeIdentity
		Employees, RetiredEmployees []struct{ Identity EmployeeIdentity }
	}
	for key, target := range map[string]any{"identity": &roster.Identity, "employees": &roster.Employees, "retiredEmployees": &roster.RetiredEmployees} {
		if continuityPresent(state[key]) {
			if err = json.Unmarshal(state[key], target); err != nil {
				return err
			}
		}
	}
	normalize := func(s string) string { return strings.ToLower(strings.TrimSpace(s)) }
	used := map[string]bool{normalize(roster.Identity.Name): true}
	for _, entry := range append(roster.Employees, roster.RetiredEmployees...) {
		used[normalize(entry.Identity.Name)] = true
	}
	var identity planFields
	if continuityPresent(counsel["identity"]) {
		identity, err = continuityObject(counsel["identity"])
		if err != nil {
			return err
		}
	} else {
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		first, err := strconv.ParseUint(id[:2], 16, 8)
		if err != nil {
			return err
		}
		name := availableCounselName(int(first), used)
		identity = planFields{"avatarStyle": json.RawMessage(`"gaze"`)}
		identity["id"], _ = json.Marshal(id)
		identity["avatarSeed"] = identity["id"]
		identity["name"], _ = json.Marshal(name)
		if kind == "open" && roster.Identity.AvatarStyle != "" {
			identity["avatarStyle"], _ = json.Marshal(roster.Identity.AvatarStyle)
		}
	}
	switch kind {
	case "open":
		counsel["sessionId"], _ = json.Marshal(task)
	case "rename":
		name, err := continuityRequired[string](action, "name")
		if err != nil || strings.TrimSpace(name) == "" || utf8.RuneCountInString(name) > 100 {
			return errors.New("name must contain 1–100 characters")
		}
		identity["name"], _ = json.Marshal(strings.TrimSpace(name))
	case "regenerateAvatar":
		seed, err := wireuuid.New()
		if err != nil {
			return err
		}
		identity["avatarSeed"], _ = json.Marshal(seed)
	default:
		return errors.New("unknown Counsel identity action")
	}
	name, err := continuityRequired[string](identity, "name")
	if err != nil {
		return err
	}
	if used[normalize(name)] {
		return errors.New("name is already used by Boss or an employee")
	}
	counsel["identity"], err = json.Marshal(identity)
	if err != nil {
		return err
	}
	if _, err = incrementEnqueueCounter(counsel, "revision"); err != nil {
		return err
	}
	state["counsel"], err = json.Marshal(counsel)
	return err
}

func availableCounselName(first int, used map[string]bool) string {
	names := [...]string{"Atlas", "Nova", "Sage", "Orion", "Clover", "Quinn"}
	for i := range names {
		name := names[(first+i)%len(names)]
		if !used[strings.ToLower(name)] {
			return name
		}
	}
	for n := 1; ; n++ {
		name := names[first%len(names)] + " " + strconv.Itoa(n)
		if !used[strings.ToLower(name)] {
			return name
		}
	}
}
