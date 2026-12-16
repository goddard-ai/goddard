package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// strictFields keeps only exact field names and rejects duplicate known keys,
// matching serde struct decoding rather than Go's case-insensitive matching.
// Unknown fields, including duplicate unknown fields, are ignored.
func strictFields(raw []byte, names ...string) (map[string]json.RawMessage, error) {
	if !utf8.Valid(raw) {
		return nil, errors.New("invalid Unicode")
	}
	known := make(map[string]bool, len(names))
	for _, name := range names {
		known[name] = true
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return nil, errors.New("expected object")
	}
	result := make(map[string]json.RawMessage)
	for decoder.More() {
		start := decoder.InputOffset()
		token, err := decoder.Token()
		if err == nil && !wirejson.ValidSurrogates(raw[start:decoder.InputOffset()]) {
			return nil, errors.New("invalid Unicode key")
		}
		if err != nil {
			return nil, err
		}
		key, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid key")
		}
		var value json.RawMessage
		if err := decoder.Decode(&value); err != nil {
			return nil, err
		}
		if known[key] {
			trimmed := bytes.TrimSpace(value)
			if len(trimmed) > 0 && trimmed[0] == '"' && !wirejson.ValidSurrogates(trimmed) {
				return nil, errors.New("invalid Unicode value")
			}
			if _, ok := result[key]; ok {
				return nil, errors.New("duplicate field")
			}
			result[key] = value
		}
	}
	if _, err := decoder.Token(); err != nil {
		return nil, err
	}
	var extra any
	if err := decoder.Decode(&extra); err != io.EOF {
		return nil, errors.New("trailing JSON")
	}
	return result, nil
}
func filteredJSON(fields map[string]json.RawMessage) []byte {
	encoded, _ := json.Marshal(fields)
	return encoded
}
