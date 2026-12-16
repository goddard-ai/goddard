package resourcebroker

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strconv"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type fieldKind uint8

const (
	textField fieldKind = iota
	uuidField
	u32Field
	u64Field
	boolField
	stringListField
	resourceSetField
	admissionField
	reservationListField
)

type fieldSpec struct {
	kind               fieldKind
	required, nullable bool
}
type schema map[string]fieldSpec

var ledgerSchema = schema{"reservations": {reservationListField, true, false}}
var policySchema = schema{
	"resident_devices": {u32Field, true, false}, "native_builds": {u32Field, true, false}, "desktop_input": {u32Field, true, false},
}
var resourceSetSchema = schema{
	"exclusive": {stringListField, false, false}, "resident_devices": {u32Field, false, false}, "native_builds": {u32Field, false, false}, "desktop_input": {u32Field, false, false},
}
var admissionSchema = schema{
	"daemon": {uuidField, true, false}, "provider": {textField, true, false}, "model": {textField, true, false},
	"live_limit": {u32Field, true, false}, "hard_cap": {u32Field, true, false}, "allow_burst": {boolField, false, false}, "skip_wait_order": {boolField, false, false},
}
var reservationSchema = schema{
	"id": {uuidField, true, false}, "task": {uuidField, true, false}, "purpose": {textField, true, false}, "resources": {resourceSetField, true, false},
	"holder_pid": {u32Field, true, false}, "daemon_pid": {u32Field, true, false}, "turn_id": {uuidField, false, true}, "owner_pid": {u32Field, false, true},
	"workload_pid": {u32Field, false, true}, "workload_started": {u64Field, false, true}, "reap_signalled_at": {u64Field, false, true},
	"requested_at": {u64Field, true, false}, "duration_seconds": {u64Field, false, false}, "deadline": {u64Field, true, false}, "granted_at": {u64Field, false, true},
	"cancelled": {boolField, true, false}, "released": {boolField, true, false}, "admission": {admissionField, false, true}, "waiting_on": {textField, false, true},
}

// object preserves unknown members, but rejects duplicate known fields as serde
// does. Resource sets and policies also deny unknown members in Rust.
func object(data []byte, fields schema, denyUnknown bool) (map[string]json.RawMessage, error) {
	if !utf8.Valid(data) || !validSurrogates(data) {
		return nil, errors.New("invalid UTF-8")
	}
	dec := json.NewDecoder(bytes.NewReader(data))
	start, err := dec.Token()
	if err != nil || start != json.Delim('{') {
		return nil, errors.New("expected object")
	}
	out := make(map[string]json.RawMessage)
	seen := make(map[string]bool)
	for dec.More() {
		token, err := dec.Token()
		if err != nil {
			return nil, err
		}
		key, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid field")
		}
		var value json.RawMessage
		if err := dec.Decode(&value); err != nil {
			return nil, err
		}
		spec, known := fields[key]
		if !known && denyUnknown {
			return nil, fmt.Errorf("unknown field %s", key)
		}
		if known {
			if seen[key] {
				return nil, fmt.Errorf("duplicate field %s", key)
			}
			seen[key] = true
			if err := validateField(value, spec); err != nil {
				return nil, fmt.Errorf("%s: %w", key, err)
			}
		}
		out[key] = value
	}
	if token, err := dec.Token(); err != nil || token != json.Delim('}') {
		return nil, errors.New("invalid object")
	}
	if _, err := dec.Token(); err != io.EOF {
		return nil, errors.New("trailing data")
	}
	for name, spec := range fields {
		if spec.required && !seen[name] {
			return nil, fmt.Errorf("missing %s", name)
		}
	}
	return out, nil
}

// encoding/json replaces unpaired UTF-16 escapes, whereas serde_json rejects
// them. Check escapes before decoding so malformed ownership data fails closed.
func validSurrogates(data []byte) bool {
	inString := false
	for i := 0; i < len(data); i++ {
		if !inString {
			if data[i] == '"' {
				inString = true
			}
			continue
		}
		if data[i] == '"' {
			inString = false
			continue
		}
		if data[i] != '\\' {
			continue
		}
		i++
		if i >= len(data) {
			return false
		}
		if data[i] != 'u' {
			continue
		}
		if i+4 >= len(data) {
			return false
		}
		value, err := strconv.ParseUint(string(data[i+1:i+5]), 16, 16)
		if err != nil {
			return false
		}
		i += 4
		if value >= 0xdc00 && value <= 0xdfff {
			return false
		}
		if value < 0xd800 || value > 0xdbff {
			continue
		}
		if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' {
			return false
		}
		low, err := strconv.ParseUint(string(data[i+3:i+7]), 16, 16)
		if err != nil || low < 0xdc00 || low > 0xdfff {
			return false
		}
		i += 6
	}
	return true
}

func validateField(data json.RawMessage, spec fieldSpec) error {
	if bytes.Equal(bytes.TrimSpace(data), []byte("null")) {
		if spec.nullable {
			return nil
		}
		return errors.New("unexpected null")
	}
	switch spec.kind {
	case textField, uuidField:
		var v string
		if err := json.Unmarshal(data, &v); err != nil {
			return err
		}
		if spec.kind == uuidField {
			_, err := wireuuid.Normalize(v)
			return err
		}
	case u32Field:
		var v uint32
		return json.Unmarshal(data, &v)
	case u64Field:
		var v uint64
		return json.Unmarshal(data, &v)
	case boolField:
		var v bool
		return json.Unmarshal(data, &v)
	case stringListField, reservationListField:
		var values []json.RawMessage
		if err := json.Unmarshal(data, &values); err != nil || values == nil {
			return errors.New("expected array")
		}
		for _, value := range values {
			var err error
			if spec.kind == stringListField {
				err = validateField(value, fieldSpec{kind: textField})
			} else {
				_, err = object(value, reservationSchema, false)
			}
			if err != nil {
				return err
			}
		}
	case resourceSetField:
		_, err := object(data, resourceSetSchema, true)
		return err
	case admissionField:
		_, err := object(data, admissionSchema, false)
		return err
	default:
		return errors.New("invalid field kind")
	}
	return nil
}
