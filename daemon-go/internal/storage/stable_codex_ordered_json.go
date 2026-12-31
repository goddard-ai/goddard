package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"math"
	"strconv"
	"strings"
)

// Preserve serde_json's insertion order and last-value behavior for duplicate
// object keys. Decode the full object before rendering to keep key positions.
func codexOrderedJSON(raw json.RawMessage) (string, error) {
	formatted, err := codexOrderedJSONUnbounded(raw)
	if err != nil {
		return "", err
	}
	return codexActivityText(formatted), nil
}

// OrderedProviderJSON produces compact provider context with serde_json key
// order and scalar formatting, without activity display truncation.
func OrderedProviderJSON(raw json.RawMessage) (string, error) {
	formatted, err := codexOrderedJSONUnbounded(raw)
	if err != nil {
		return "", err
	}
	var out bytes.Buffer
	if err := json.Compact(&out, []byte(formatted)); err != nil {
		return "", err
	}
	return out.String(), nil
}

func codexOrderedJSONUnbounded(raw json.RawMessage) (string, error) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	var write func(*bytes.Buffer, int) error
	write = func(out *bytes.Buffer, depth int) error {
		tok, err := decoder.Token()
		if err != nil {
			return err
		}
		delim, compound := tok.(json.Delim)
		if !compound {
			if n, ok := tok.(json.Number); ok {
				formatted, err := codexJSONNumber(string(n))
				if err != nil {
					return err
				}
				out.WriteString(formatted)
				return nil
			}
			return codexWriteJSONScalar(out, tok)
		}
		if delim != '{' && delim != '[' {
			return errors.New("invalid ordered JSON")
		}
		type entry struct {
			key   string
			value []byte
		}
		var entries []entry
		positions := map[string]int{}
		for decoder.More() {
			var key string
			if delim == '{' {
				token, err := decoder.Token()
				if err != nil {
					return err
				}
				var ok bool
				key, ok = token.(string)
				if !ok {
					return errors.New("invalid ordered JSON")
				}
			}
			var value bytes.Buffer
			if err := write(&value, depth+1); err != nil {
				return err
			}
			if index, exists := positions[key]; delim == '{' && exists {
				entries[index].value = value.Bytes()
			} else {
				if delim == '{' {
					positions[key] = len(entries)
				}
				entries = append(entries, entry{key: key, value: value.Bytes()})
			}
		}
		end, err := decoder.Token()
		if err != nil {
			return err
		}
		if (delim == '{' && end != json.Delim('}')) || (delim == '[' && end != json.Delim(']')) {
			return errors.New("invalid ordered JSON")
		}
		out.WriteByte(byte(delim))
		for i, item := range entries {
			if i > 0 {
				out.WriteByte(',')
			}
			out.WriteByte('\n')
			for j := 0; j < depth+1; j++ {
				out.WriteString("  ")
			}
			if delim == '{' {
				if err := codexWriteJSONScalar(out, item.key); err != nil {
					return err
				}
				out.WriteString(": ")
			}
			out.Write(item.value)
		}
		if len(entries) > 0 {
			out.WriteByte('\n')
			for i := 0; i < depth; i++ {
				out.WriteString("  ")
			}
		}
		out.WriteByte(byte(end.(json.Delim)))
		return nil
	}
	var result bytes.Buffer
	if err := write(&result, 0); err != nil {
		return "", errors.New("invalid ordered JSON")
	}
	if _, err := decoder.Token(); err != io.EOF {
		return "", errors.New("invalid ordered JSON")
	}
	return result.String(), nil
}

func codexWriteJSONScalar(out *bytes.Buffer, value any) error {
	var scalar bytes.Buffer
	enc := json.NewEncoder(&scalar)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(value); err != nil {
		return err
	}
	out.Write(codexJSONLineSeparators(bytes.TrimSuffix(scalar.Bytes(), []byte("\n"))))
	return nil
}

// Match serde_json's integer and finite f64 rendering for provider metadata.
func codexJSONNumber(number string) (string, error) {
	if number == "-0" {
		return "-0.0", nil
	}
	if !strings.ContainsAny(number, ".eE") {
		if strings.HasPrefix(number, "-") {
			if _, err := strconv.ParseInt(number, 10, 64); err == nil {
				return number, nil
			}
		} else if _, err := strconv.ParseUint(number, 10, 64); err == nil {
			return number, nil
		}
	}
	value, err := strconv.ParseFloat(number, 64)
	if err != nil || math.IsInf(value, 0) || math.IsNaN(value) {
		return "", errors.New("invalid JSON number")
	}
	abs := math.Abs(value)
	if abs == 0 || (abs >= 1e-5 && abs < 1e16) {
		text := strconv.FormatFloat(value, 'f', -1, 64)
		if !strings.Contains(text, ".") {
			text += ".0"
		}
		return text, nil
	}
	text := strconv.FormatFloat(value, 'e', -1, 64)
	parts := strings.SplitN(text, "e", 2)
	exponent, err := strconv.Atoi(parts[1])
	if err != nil {
		return "", err
	}
	if exponent >= 0 {
		return parts[0] + "e+" + strconv.Itoa(exponent), nil
	}
	return parts[0] + "e" + strconv.Itoa(exponent), nil
}

// Go escapes these valid JSON characters even with HTML escaping disabled;
// serde_json writes them literally. Skip escaped backslashes to preserve text.
func codexJSONLineSeparators(raw []byte) []byte {
	var result bytes.Buffer
	for i := 0; i < len(raw); i++ {
		if raw[i] == '\\' && i+1 < len(raw) {
			if raw[i+1] == '\\' {
				result.Write(raw[i : i+2])
				i++
				continue
			}
			if i+6 <= len(raw) && (string(raw[i:i+6]) == `\u2028` || string(raw[i:i+6]) == `\u2029`) {
				if raw[i+5] == '8' {
					result.WriteRune('\u2028')
				} else {
					result.WriteRune('\u2029')
				}
				i += 5
				continue
			}
		}
		result.WriteByte(raw[i])
	}
	return result.Bytes()
}

// Keep the first insertion position and the last value for duplicate keys,
// matching serde_json's preserve_order map behavior.
type orderedProviderEntry struct {
	key   string
	value json.RawMessage
}

func orderedProviderEntries(raw json.RawMessage) ([]orderedProviderEntry, error) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return nil, errors.New("invalid ordered object")
	}
	var entries []orderedProviderEntry
	positions := map[string]int{}
	for decoder.More() {
		token, err = decoder.Token()
		if err != nil {
			return nil, err
		}
		key, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid ordered object")
		}
		var value json.RawMessage
		if err := decoder.Decode(&value); err != nil {
			return nil, err
		}
		if i, ok := positions[key]; ok {
			entries[i].value = value
		} else {
			positions[key] = len(entries)
			entries = append(entries, orderedProviderEntry{key, value})
		}
	}
	if token, err = decoder.Token(); err != nil || token != json.Delim('}') {
		return nil, errors.New("invalid ordered object")
	}
	if _, err = decoder.Token(); err != io.EOF {
		return nil, errors.New("invalid ordered object")
	}
	return entries, nil
}
