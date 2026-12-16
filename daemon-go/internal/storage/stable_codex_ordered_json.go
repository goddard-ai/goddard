package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
)

// Preserve provider object order as Rust's serde_json preserve_order does.
// Ambiguous duplicate keys remain fenced until their overwrite semantics are
// represented without changing the original key position.
func codexOrderedJSON(raw json.RawMessage) (string, error) {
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
			var scalar bytes.Buffer
			enc := json.NewEncoder(&scalar)
			enc.SetEscapeHTML(false)
			if err := enc.Encode(tok); err != nil {
				return err
			}
			out.Write(codexJSONLineSeparators(bytes.TrimSuffix(scalar.Bytes(), []byte("\n"))))
			return nil
		}
		if delim != '{' && delim != '[' {
			return errors.New("invalid ordered JSON")
		}
		out.WriteByte(byte(delim))
		seen := map[string]bool{}
		count := 0
		for decoder.More() {
			if count != 0 {
				out.WriteByte(',')
			}
			out.WriteByte('\n')
			for i := 0; i < depth+1; i++ {
				out.WriteString("  ")
			}
			if delim == '{' {
				token, err := decoder.Token()
				if err != nil {
					return err
				}
				key, ok := token.(string)
				if !ok || seen[key] {
					return errors.New("ambiguous ordered JSON")
				}
				seen[key] = true
				var encoded bytes.Buffer
				enc := json.NewEncoder(&encoded)
				enc.SetEscapeHTML(false)
				if err := enc.Encode(key); err != nil {
					return err
				}
				out.Write(codexJSONLineSeparators(bytes.TrimSuffix(encoded.Bytes(), []byte("\n"))))
				out.WriteString(": ")
			}
			if err := write(out, depth+1); err != nil {
				return err
			}
			count++
		}
		end, err := decoder.Token()
		if err != nil {
			return err
		}
		if (delim == '{' && end != json.Delim('}')) || (delim == '[' && end != json.Delim(']')) {
			return errors.New("invalid ordered JSON")
		}
		if count > 0 {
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
	return codexActivityText(result.String()), nil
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
