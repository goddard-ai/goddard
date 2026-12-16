package wirejson

import "encoding/hex"

// encoding/json replaces lone UTF-16 surrogates; serde_json rejects them.
func ValidSurrogates(data []byte) bool {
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
		b, err := hex.DecodeString(string(data[i+1 : i+5]))
		if err != nil {
			return false
		}
		code := uint16(b[0])<<8 | uint16(b[1])
		i += 4
		if code >= 0xdc00 && code <= 0xdfff {
			return false
		}
		if code >= 0xd800 && code <= 0xdbff {
			if i+6 >= len(data) || data[i+1] != '\\' || data[i+2] != 'u' {
				return false
			}
			b, err = hex.DecodeString(string(data[i+3 : i+7]))
			if err != nil {
				return false
			}
			low := uint16(b[0])<<8 | uint16(b[1])
			if low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}
