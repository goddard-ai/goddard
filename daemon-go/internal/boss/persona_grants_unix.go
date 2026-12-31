//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	pathpkg "path"
	"strings"

	"golang.org/x/sys/unix"
)

func personaStrings(fields planFields, key string) ([]string, error) {
	items, err := continuityArray(fields, key)
	if err != nil {
		return nil, err
	}
	values := make([]string, len(items))
	for i, raw := range items {
		if !continuityPresent(raw) || json.Unmarshal(raw, &values[i]) != nil {
			return nil, errors.New("invalid persona " + key)
		}
	}
	return values, nil
}

func validatePersonaPin(root, name string) error {
	clean, err := bossFilePath(name, false)
	if err != nil {
		return err
	}
	original := strings.ToLower(pathpkg.Clean(name))
	if original == "memory" || strings.HasPrefix(original, "memory/") {
		return errors.New("pinned files cannot point into legacy memory storage")
	}
	dir, base := pathpkg.Split(clean)
	parent, err := bossDirectory(root, pathpkg.Join("boss/files", dir), false)
	if errors.Is(err, unix.ENOENT) {
		return nil
	}
	if err != nil {
		return err
	}
	defer parent.Close()
	var st unix.Stat_t
	err = unix.Fstatat(int(parent.Fd()), base, &st, unix.AT_SYMLINK_NOFOLLOW)
	if errors.Is(err, unix.ENOENT) {
		return nil
	}
	if err != nil {
		return err
	}
	if st.Mode&unix.S_IFMT == unix.S_IFLNK {
		return errors.New("symlinks are not allowed in Boss files")
	}
	return nil
}

func knownPersonaBucket(root, id string) bool {
	if id == "" || len(id) > 128 || id == "." || id == ".." {
		return false
	}
	for _, c := range id {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-' || c == '_' || c == '.') {
			return false
		}
	}
	parent, err := bossDirectory(root, "boss/files/memory-engine/buckets/"+id, false)
	if err != nil {
		return false
	}
	defer parent.Close()
	data, err := readBossFile(int(parent.Fd()), "BUCKET.json")
	if err != nil {
		return false
	}
	var bucket struct {
		ID   string
		Name *string
	}
	return json.Unmarshal([]byte(data), &bucket) == nil && bucket.ID == id && bucket.Name != nil
}

func personaPermissions(root string, raw json.RawMessage) (planFields, error) {
	fields, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	permissions := planFields{}
	for _, key := range []string{"summonEmployees", "computerUse"} {
		value, err := bossBoolDefault(fields, key)
		if err != nil {
			return nil, err
		}
		permissions[key], _ = json.Marshal(value)
	}
	for _, key := range []string{"bucketIds", "integrationIds"} {
		values, err := personaStrings(fields, key)
		if err != nil {
			return nil, err
		}
		if key == "bucketIds" {
			for _, id := range values {
				if !knownPersonaBucket(root, id) {
					return nil, errors.New("unknown memory bucket")
				}
			}
		}
		permissions[key], _ = json.Marshal(values)
	}
	return permissions, nil
}

// SummonPermissions snapshots grants for an assignment. This entry point is
// restricted to coordinator summons. Delegated employees also need a ceiling.
func (g *PromptAuthorityGate) SummonPermissions(inherited, overrides json.RawMessage, assistant bool) (json.RawMessage, error) {
	root := g.owner.Root()
	grants, err := personaPermissions(root, inherited)
	if err != nil {
		return nil, err
	}
	if assistant {
		return json.RawMessage(`{"bucketIds":[],"integrationIds":[],"summonEmployees":false,"computerUse":false}`), nil
	}
	if !continuityPresent(overrides) {
		return json.Marshal(grants)
	}
	changes, err := continuityObject(overrides)
	if err != nil {
		return nil, err
	}
	for key, value := range changes {
		if _, ok := grants[key]; !ok {
			return nil, errors.New("unknown employee permission")
		}
		if continuityPresent(value) {
			grants[key] = value
		}
	}
	raw, err := json.Marshal(grants)
	if err != nil {
		return nil, err
	}
	checked, err := personaPermissions(root, raw)
	if err != nil {
		return nil, err
	}
	return json.Marshal(checked)
}
