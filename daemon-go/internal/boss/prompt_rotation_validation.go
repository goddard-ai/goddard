package boss

import (
	"encoding/json"
	"errors"
)

func rotationEnum(fields map[string]json.RawMessage, name string, values ...string) error {
	value, err := continuityRequired[string](fields, name)
	if err != nil {
		return err
	}
	for _, candidate := range values {
		if value == candidate {
			return nil
		}
	}
	return errors.New("invalid Boss rotation enum: " + name)
}

func rotationOptional[T any](fields map[string]json.RawMessage, name string) error {
	if continuityPresent(fields[name]) {
		_, err := continuityRequired[T](fields, name)
		return err
	}
	return nil
}

func rotationOptionalUUID(fields map[string]json.RawMessage, name string) error {
	if continuityPresent(fields[name]) {
		_, err := continuityUUID(fields, name)
		return err
	}
	return nil
}

func rotationStage(fields map[string]json.RawMessage, name string) error {
	return rotationEnum(fields, name, "triggered", "intakeFrozen", "intentPersisted", "successorPrepared", "pointerPublished", "predecessorFenced", "ownershipCommitted", "successorActivated", "recovered", "recoveryPaused", "blocked", "cancelled", "failed")
}

func compactionStage(fields map[string]json.RawMessage) error {
	return rotationEnum(fields, "stage", "attempted", "started", "completed", "failed")
}

func rotationTaggedOutcome(raw json.RawMessage, validation bool) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	kind, err := continuityRequired[string](fields, "type")
	if err != nil {
		return err
	}
	if validation && kind == "notRun" {
		return nil
	}
	if (validation && kind != "passed" && kind != "failed") || (!validation && kind != "activated" && kind != "blocked" && kind != "cancelled" && kind != "failed") {
		return errors.New("invalid Boss rotation outcome")
	}
	if _, err := continuityRequired[uint64](fields, "at"); err != nil {
		return err
	}
	if kind != "passed" && kind != "activated" {
		_, err = continuityRequired[string](fields, "cause")
	}
	return err
}

func rotationBounds(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	for _, name := range []string{"compactionFloor", "currentContext", "maxGrowth", "safetyMargin"} {
		if _, err := continuityRequired[uint64](fields, name); err != nil {
			return err
		}
	}
	return nil
}

func rotationGuard(raw json.RawMessage) error {
	var unit string
	if json.Unmarshal(raw, &unit) == nil {
		if unit == "unguarded" {
			return nil
		}
		return errors.New("invalid Boss rotation guard")
	}
	fields, err := continuityObject(raw)
	if err != nil || len(fields) != 1 {
		return errors.New("invalid Boss rotation guard")
	}
	for kind, value := range fields {
		if kind != "admitted" && kind != "blocked" {
			return errors.New("invalid Boss rotation guard")
		}
		guard, err := continuityObject(value)
		if err != nil {
			return err
		}
		if kind == "admitted" || continuityPresent(guard["bounds"]) {
			return rotationBounds(guard["bounds"])
		}
	}
	return nil
}

func validateRotationDiagnostics(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	if _, ok := fields["cause"]; ok {
		if err := rotationEnum(fields, "cause", "contextThreshold", "requested", "incident", "unknown"); err != nil {
			return err
		}
	}
	if continuityPresent(fields["provider"]) {
		if err := validateContinuityProvider(fields); err != nil {
			return err
		}
	}
	for _, name := range []string{"model", "lastError"} {
		if err := rotationOptional[string](fields, name); err != nil {
			return err
		}
	}
	for _, name := range []string{"headroom", "admissionWaitMs", "lastErrorAt"} {
		if err := rotationOptional[uint64](fields, name); err != nil {
			return err
		}
	}
	if err := rotationOptional[float64](fields, "contextThreshold"); err != nil {
		return err
	}
	if _, ok := fields["failedAttempts"]; ok {
		if _, err := continuityRequired[uint32](fields, "failedAttempts"); err != nil {
			return err
		}
	}
	if raw := fields["instruction"]; continuityPresent(raw) {
		item, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityUUID(item, "personaId"); err != nil {
			return err
		}
		if err := rotationOptional[uint32](item, "baseRevision"); err != nil {
			return err
		}
		if err := rotationOptional[string](item, "digest"); err != nil {
			return err
		}
	}
	if raw := fields["usage"]; continuityPresent(raw) {
		item, err := continuityObject(raw)
		if err != nil {
			return err
		}
		for _, name := range []string{"contextTokens", "contextWindow"} {
			if err := rotationOptional[uint64](item, name); err != nil {
				return err
			}
		}
		if err := rotationEnum(item, "source", "providerReport", "conservativeBound"); err != nil {
			return err
		}
	}
	if raw := fields["eventBoundary"]; continuityPresent(raw) {
		item, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityUUID(item, "sessionId"); err != nil {
			return err
		}
		if _, err := continuityRequired[uint64](item, "messageCount"); err != nil {
			return err
		}
		if err := rotationOptionalUUID(item, "lastMessageId"); err != nil {
			return err
		}
	}
	if raw, ok := fields["guard"]; ok {
		if err := rotationGuard(raw); err != nil {
			return err
		}
	}
	if raw, ok := fields["validation"]; ok {
		if err := rotationTaggedOutcome(raw, true); err != nil {
			return err
		}
	}
	if raw := fields["terminal"]; continuityPresent(raw) {
		if err := rotationTaggedOutcome(raw, false); err != nil {
			return err
		}
	}
	stages, err := continuityArray(fields, "stages")
	if err != nil {
		return err
	}
	for _, raw := range stages {
		stage, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if err := rotationStage(stage, "stage"); err != nil {
			return err
		}
		if _, err := continuityRequired[uint64](stage, "at"); err != nil {
			return err
		}
	}
	return nil
}

func validateRotationIntent(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	for _, name := range []string{"bossId", "oldSessionId", "newSessionId"} {
		if _, err := continuityUUID(fields, name); err != nil {
			return err
		}
	}
	for _, name := range []string{"oldGeneration", "createdAt"} {
		if _, err := continuityRequired[uint64](fields, name); err != nil {
			return err
		}
	}
	if err := rotationOptional[uint64](fields, "committedAt"); err != nil {
		return err
	}
	for _, name := range []string{"reason", "identityDigest", "provider", "model"} {
		if err := rotationOptional[string](fields, name); err != nil {
			return err
		}
	}
	if _, ok := fields["mode"]; ok {
		if err := rotationEnum(fields, "mode", "strict", "bestEffort"); err != nil {
			return err
		}
	}
	if raw := fields["providerQualification"]; continuityPresent(raw) {
		qualification, err := continuityObject(raw)
		if err != nil {
			return err
		}
		kind, err := continuityRequired[string](qualification, "status")
		if err != nil || (kind != "runtimeVerified" && kind != "codeVerified" && kind != "unqualified") {
			return errors.New("invalid Boss provider qualification")
		}
		detail, err := continuityObject(qualification["detail"])
		if err != nil {
			return err
		}
		name := "detail"
		if kind == "unqualified" {
			name = "reason"
		}
		if _, err := continuityRequired[string](detail, name); err != nil {
			return err
		}
	}
	if raw, ok := fields["diagnostics"]; ok {
		if err := validateRotationDiagnostics(raw); err != nil {
			return err
		}
	}
	return nil
}

func validateRotationSignal(raw json.RawMessage) error {
	fields, err := continuityObject(raw)
	if err != nil {
		return err
	}
	kind, err := continuityRequired[string](fields, "type")
	if err != nil || (kind != "compaction" && kind != "compactionTelemetryGap") {
		return errors.New("invalid Boss rotation signal")
	}
	if _, err := continuityRequired[uint64](fields, "at"); err != nil {
		return err
	}
	if _, err := continuityUUID(fields, "sessionId"); err != nil {
		return err
	}
	if err := rotationOptional[uint64](fields, "generation"); err != nil {
		return err
	}
	if err := rotationOptionalUUID(fields, "rotationId"); err != nil {
		return err
	}
	if kind == "compaction" {
		if err := rotationOptionalUUID(fields, "runtimeId"); err != nil {
			return err
		}
		if err := compactionStage(fields); err != nil {
			return err
		}
		if err := rotationEnum(fields, "origin", "daemonCommand", "providerAutonomous", "unknown"); err != nil {
			return err
		}
	}
	return nil
}

func validateRotationJournal(fields map[string]json.RawMessage) error {
	if _, ok := fields["generation"]; ok {
		if _, err := continuityRequired[uint64](fields, "generation"); err != nil {
			return err
		}
	}
	if err := rotationOptionalUUID(fields, "activeSessionId"); err != nil {
		return err
	}
	if raw := fields["intent"]; continuityPresent(raw) {
		if err := validateRotationIntent(raw); err != nil {
			return err
		}
	}
	rotations, err := continuityArray(fields, "rotations")
	if err != nil {
		return err
	}
	for _, raw := range rotations {
		if err := validateRotationIntent(raw); err != nil {
			return err
		}
	}
	signals, err := continuityArray(fields, "signals")
	if err != nil {
		return err
	}
	for _, raw := range signals {
		if err := validateRotationSignal(raw); err != nil {
			return err
		}
	}
	if raw := fields["incident"]; continuityPresent(raw) {
		incident, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityRequired[uint64](incident, "at"); err != nil {
			return err
		}
		if _, err := continuityUUID(incident, "sessionId"); err != nil {
			return err
		}
		if err := rotationOptional[uint64](incident, "generation"); err != nil {
			return err
		}
		if err := compactionStage(incident); err != nil {
			return err
		}
	}
	return nil
}
