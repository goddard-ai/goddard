package boss

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func continuityRequired[T any](fields map[string]json.RawMessage, name string) (T, error) {
	var value *T
	if err := json.Unmarshal(fields[name], &value); err != nil || value == nil {
		var zero T
		return zero, errors.New("invalid Boss continuity field: " + name)
	}
	return *value, nil
}

func continuityUUID(fields map[string]json.RawMessage, name string) (string, error) {
	value, err := continuityRequired[string](fields, name)
	if err != nil {
		return "", err
	}
	return wireuuid.Normalize(value)
}

func continuityArray(fields map[string]json.RawMessage, name string) ([]json.RawMessage, error) {
	raw, exists := fields[name]
	if !exists {
		return nil, nil
	}
	var values []json.RawMessage
	if json.Unmarshal(raw, &values) != nil || values == nil {
		return nil, errors.New("invalid Boss continuity array: " + name)
	}
	return values, nil
}

func continuityPresent(raw json.RawMessage) bool {
	trimmed := bytes.TrimSpace(raw)
	return len(trimmed) != 0 && !bytes.Equal(trimmed, []byte("null"))
}

func validateContinuityMetadata(fields map[string]json.RawMessage) error {
	cleared, err := continuityArray(fields, "clearedNotificationIds")
	if err != nil {
		return err
	}
	for _, raw := range cleared {
		var id *string
		if json.Unmarshal(raw, &id) != nil || id == nil {
			return errors.New("invalid cleared Boss notification identity")
		}
		if _, err := wireuuid.Normalize(*id); err != nil {
			return err
		}
	}
	incidents, err := continuityArray(fields, "compactionIncidents")
	if err != nil {
		return err
	}
	for _, raw := range incidents {
		item, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityUUID(item, "sessionId"); err != nil {
			return err
		}
		if _, err := continuityRequired[uint64](item, "detectedAt"); err != nil {
			return err
		}
		if _, err := continuityRequired[string](item, "detail"); err != nil {
			return err
		}
		if _, exists := item["fenced"]; exists {
			if _, err := continuityRequired[bool](item, "fenced"); err != nil {
				return err
			}
		}
	}
	if raw := fields["rotationRequest"]; continuityPresent(raw) {
		request, err := continuityObject(raw)
		if err != nil {
			return err
		}
		if _, err := continuityRequired[uint64](request, "requestedAt"); err != nil {
			return err
		}
		if _, err := continuityRequired[string](request, "reason"); err != nil {
			return err
		}
	}
	return nil
}

type continuityAttempt struct {
	delivery, session, runtime, attempt, digest string
	generation                                  uint64
}

func parseContinuityAttempt(raw json.RawMessage) (continuityAttempt, error) {
	var result continuityAttempt
	fields, err := continuityObject(raw)
	if err != nil {
		return result, err
	}
	if result.delivery, err = continuityRequired[string](fields, "deliveryId"); err != nil {
		return result, err
	}
	if result.session, err = continuityUUID(fields, "sessionId"); err != nil {
		return result, err
	}
	if result.generation, err = continuityRequired[uint64](fields, "generation"); err != nil {
		return result, err
	}
	if result.runtime, err = continuityUUID(fields, "runtimeId"); err != nil {
		return result, err
	}
	if result.attempt, err = continuityUUID(fields, "attemptId"); err != nil {
		return result, err
	}
	if result.digest, err = continuityRequired[string](fields, "packageDigest"); err != nil {
		return result, err
	}
	return result, nil
}

type continuityContent struct {
	identity, scope, instructions, context string
}

func parseContinuityContent(raw json.RawMessage) (continuityContent, error) {
	var result continuityContent
	fields, err := continuityObject(raw)
	if err != nil {
		return result, err
	}
	result.identity, err = continuityRequired[string](fields, "identityRevision")
	if err != nil {
		return result, err
	}
	result.scope, err = continuityRequired[string](fields, "scope")
	if err != nil || (result.scope != "coordinator" && result.scope != "planning") {
		return result, errors.New("invalid Boss continuity scope")
	}
	result.instructions, err = continuityRequired[string](fields, "instructions")
	if err != nil {
		return result, err
	}
	result.context, err = continuityRequired[string](fields, "context")
	if err != nil {
		return result, err
	}
	return result, nil
}

func continuityPackageDigest(raw json.RawMessage) (string, error) {
	content, err := parseContinuityContent(raw)
	if err != nil {
		return "", err
	}
	if content.identity == "" || content.instructions == "" {
		return "", errors.New("Boss continuity package identity is missing")
	}
	// serde_json writes the struct's fields in declaration order, without HTML
	// escaping. quotePath implements the same string encoding.
	encoded := `{"identityRevision":` + quotePath(content.identity) + `,"scope":` + quotePath(content.scope) + `,"instructions":` + quotePath(content.instructions) + `,"context":` + quotePath(content.context) + `}`
	sum := sha256.Sum256([]byte(encoded))
	return hex.EncodeToString(sum[:]), nil
}

func validateContinuityDeliveries(fields map[string]json.RawMessage) error {
	deliveries, err := continuityArray(fields, "deliveries")
	if err != nil {
		return err
	}
	accepted := make(map[continuityAttempt]struct{})
	for _, raw := range deliveries {
		item, err := continuityObject(raw)
		if err != nil {
			return err
		}
		id, err := continuityRequired[string](item, "deliveryId")
		if err != nil {
			return err
		}
		session, err := continuityUUID(item, "sessionId")
		if err != nil {
			return err
		}
		generation, err := continuityRequired[uint64](item, "generation")
		if err != nil {
			return err
		}
		kind, err := continuityRequired[string](item, "kind")
		if err != nil || kind != "sessionHandoff" {
			return errors.New("invalid Boss continuity delivery kind")
		}
		status, err := continuityRequired[string](item, "status")
		if err != nil || (status != "prepared" && status != "submitted" && status != "accepted" && status != "rejected") {
			return errors.New("invalid Boss continuity delivery status")
		}
		if _, err = continuityRequired[uint32](item, "attempts"); err != nil {
			return err
		}
		for _, name := range []string{"createdAt", "updatedAt"} {
			if _, err = continuityRequired[uint64](item, name); err != nil {
				return err
			}
		}
		hasPackage, hasAttempt := continuityPresent(item["package"]), continuityPresent(item["attempt"])
		if !hasPackage {
			if hasAttempt {
				return errors.New("Boss continuity attempt has no package")
			}
			continue
		}
		digest, err := continuityPackageDigest(item["package"])
		if err != nil {
			return err
		}
		if !hasAttempt {
			if status != "prepared" {
				return errors.New("Boss continuity package has no receipt correlation")
			}
			continue
		}
		attempt, err := parseContinuityAttempt(item["attempt"])
		if err != nil {
			return err
		}
		if status == "prepared" || attempt.delivery != id || attempt.session != session || attempt.generation != generation || attempt.digest != digest {
			return errors.New("Boss continuity package binding is invalid")
		}
		if status == "accepted" {
			accepted[attempt] = struct{}{}
		}
	}
	receipts, err := continuityArray(fields, "providerReceipts")
	if err != nil {
		return err
	}
	for _, raw := range receipts {
		receipt, err := continuityObject(raw)
		if err != nil {
			return err
		}
		attempt, err := parseContinuityAttempt(receipt["attempt"])
		if err != nil {
			return err
		}
		for _, name := range []string{"native_session", "native_request"} {
			value, err := continuityRequired[string](receipt, name)
			if err != nil || value == "" {
				return errors.New("invalid Boss provider receipt identity")
			}
		}
		if _, ok := accepted[attempt]; !ok {
			return errors.New("invalid Boss provider receipt binding")
		}
	}
	return nil
}
