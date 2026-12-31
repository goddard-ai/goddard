//go:build darwin || linux

package boss

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	pathpkg "path"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func normalizePlanFile(reference string) (string, error) {
	name, err := bossFilePath(strings.TrimSpace(reference), false)
	if err != nil {
		return "", err
	}
	if !strings.HasSuffix(name, ".md") {
		return "", errors.New("plan files are named like `auth.md` under plans/")
	}
	if strings.HasPrefix(name, "workspace/") {
		name = strings.TrimPrefix(name, "workspace/")
	} else {
		name = strings.TrimPrefix(name, "memory/")
	}
	return "plans/" + strings.TrimPrefix(name, "plans/"), nil
}

func findPlan(plans []json.RawMessage, reference string) (int, map[string]json.RawMessage, error) {
	id, idErr := wireuuid.Normalize(strings.TrimSpace(reference))
	name, fileErr := normalizePlanFile(reference)
	for index, raw := range plans {
		plan, err := continuityObject(raw)
		if err != nil {
			return -1, nil, err
		}
		if idErr == nil {
			for _, key := range []string{"id", "sessionId"} {
				value, err := continuityUUID(plan, key)
				if err != nil {
					return -1, nil, err
				}
				if value == id {
					return index, plan, nil
				}
			}
		} else if fileErr == nil {
			file, err := continuityRequired[string](plan, "planFile")
			if err != nil {
				return -1, nil, err
			}
			if file == name {
				return index, plan, nil
			}
		}
	}
	return -1, nil, planFailure("missingPlan", "plan is missing; select a plan")
}

func (g fileGrant) previewPlan(root string, state map[string]json.RawMessage, reference string) (any, error) {
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return nil, err
	}
	_, plan, err := findPlan(plans, reference)
	if err != nil {
		return nil, err
	}
	id, err := continuityUUID(plan, "id")
	if err != nil {
		return nil, err
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return nil, err
	}
	owner, err := continuityUUID(identity, "id")
	if err != nil {
		return nil, err
	}
	name, err := continuityRequired[string](plan, "planFile")
	if err != nil {
		return nil, err
	}
	if !g.allows(name, false) {
		return nil, errors.New("persona does not grant access to this Boss file")
	}
	revisions, err := continuityArray(plan, "approvedRevisions")
	if err != nil {
		return nil, err
	}
	var content string
	if len(revisions) > 0 {
		latest, err := continuityObject(revisions[len(revisions)-1])
		if err != nil {
			return nil, err
		}
		revision, err := continuityUUID(latest, "id")
		if err != nil {
			return nil, err
		}
		review, err := continuityObject(latest["review"])
		if err != nil {
			return nil, err
		}
		digest, err := continuityRequired[string](review, "contentDigest")
		if err != nil {
			return nil, err
		}
		content, err = approvedPlanContent(plan, owner, id, revision, &digest)
		if err != nil {
			return nil, err
		}
	} else {
		content, err = readPlanSnapshot(root, name)
		if err != nil {
			return nil, planFailure("captureFailed", fmt.Sprintf("could not capture plan for approval: %v; restore the document and review it again", err))
		}
	}
	sum := sha256.Sum256([]byte(content))
	return map[string]any{"type": "planPreview", "content": content, "reviewed": map[string]string{"ownerId": owner, "planId": id, "contentDigest": hex.EncodeToString(sum[:])}}, nil
}

func readPlanSnapshot(root, name string) (string, error) {
	name, err := normalizePlanFile(name)
	if err != nil {
		return "", err
	}
	dir, base := pathpkg.Split(name)
	parent, err := bossDirectory(root, pathpkg.Join("boss/files", dir), false)
	if err != nil {
		return "", err
	}
	defer parent.Close()
	return readBossFile(int(parent.Fd()), base)
}
