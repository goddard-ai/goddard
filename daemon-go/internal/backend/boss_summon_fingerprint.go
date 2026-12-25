package backend

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"reflect"
	"strings"
)

// BossSummonFingerprints encodes the request intent stored by Rust. Resolving
// persona or model defaults must happen after this step so a retry survives
// changes to those defaults. Legacy is present only when Rust permits the
// pre-purpose fingerprint as a retry match.
func BossSummonFingerprints(input BossSummonRequest) (current, legacy string, err error) {
	kind, purpose := input.AssignmentKind, input.Purpose
	if input.WorkGoal == "assistant" {
		research, helping := "research", "helping"
		kind, purpose = &research, &helping
	}
	explicitPurpose := purpose != nil
	if purpose == nil && kind != nil {
		var resolved string
		switch *kind {
		case "implementation":
			resolved = "building"
		case "research":
			resolved = "helping"
		default:
			return "", "", errors.New("invalid Boss summon assignment kind")
		}
		purpose = &resolved
	}
	assignment := "implementation"
	if kind != nil {
		assignment = *kind
	}
	prerequisites := input.Prerequisites
	if prerequisites == nil {
		prerequisites = []string{}
	}
	fields := map[string]any{
		"personaId": input.PersonaID, "jobTitle": input.JobTitle, "prompt": input.Prompt,
		"project": input.Project, "provider": input.Provider, "model": input.Model,
		"reasoningEffort": input.ReasoningEffort, "workspace": input.Workspace,
		"baseBranch": input.BaseBranch, "adoptWorktree": input.AdoptWorktree,
		"permissions": input.Permissions, "bossAuthority": input.BossAuthority,
		"workGoal": input.WorkGoal, "icon": input.Icon, "resources": input.Resources,
		"allowBurst": input.AllowBurst, "groupId": input.GroupID, "priority": input.Priority,
		"outcomeId": input.OutcomeID, "newOutcome": input.NewOutcome,
		"afterSuccess": input.AfterSuccess, "finishesOutcome": input.FinishesOutcome,
		"prerequisites": prerequisites, "plan": input.Plan, "item": input.Item,
		"assignmentKind": assignment, "needsAttention": input.NeedsAttention,
	}
	if input.ServiceTier != nil {
		fields["serviceTier"] = *input.ServiceTier
	}
	if !explicitPurpose {
		legacy, err = encodeSummonFingerprint(fields)
		if err != nil {
			return "", "", err
		}
	}
	if purpose != nil {
		fields["purpose"] = *purpose
	}
	current, err = encodeSummonFingerprint(fields)
	return current, legacy, err
}

func encodeSummonFingerprint(fields map[string]any) (string, error) {
	var encoded bytes.Buffer
	encoder := json.NewEncoder(&encoded)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(fields); err != nil {
		return "", err
	}
	return strings.TrimSuffix(encoded.String(), "\n"), nil
}

// MatchBossSummonFingerprint ignores JSON encoding differences such as object
// member order and escapes, while preserving the stored request's field set
// and exact numeric representations.
func MatchBossSummonFingerprint(stored string, expected ...string) bool {
	for _, value := range expected {
		if value != "" && stored == value {
			return true
		}
	}
	decode := func(raw string) (map[string]any, bool) {
		decoder := json.NewDecoder(strings.NewReader(raw))
		decoder.UseNumber()
		var fields map[string]any
		if decoder.Decode(&fields) != nil || fields == nil {
			return nil, false
		}
		var extra any
		return fields, decoder.Decode(&extra) == io.EOF
	}
	original, ok := decode(stored)
	if !ok {
		return false
	}
	for _, raw := range expected {
		if fields, ok := decode(raw); ok && reflect.DeepEqual(original, fields) {
			return true
		}
	}
	return false
}
