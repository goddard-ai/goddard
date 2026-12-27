// Package wireuuid parses the UUID formats accepted by the Rust protocol.
package wireuuid

import (
	"crypto/rand"
	"encoding/hex"
	"errors"
	"strings"
)

func Normalize(value string) (string, error) {
	switch {
	case len(value) == 38 && value[0] == '{' && value[37] == '}':
		value = value[1:37]
	case len(value) == 45 && strings.HasPrefix(value, "urn:uuid:"):
		value = value[9:]
	}
	if len(value) == 36 {
		if value[8] != '-' || value[13] != '-' || value[18] != '-' || value[23] != '-' {
			return "", errors.New("invalid UUID")
		}
		value = value[:8] + value[9:13] + value[14:18] + value[19:23] + value[24:]
	}
	if len(value) != 32 {
		return "", errors.New("invalid UUID")
	}
	if _, err := hex.DecodeString(value); err != nil {
		return "", errors.New("invalid UUID")
	}
	value = strings.ToLower(value)
	return value[:8] + "-" + value[8:12] + "-" + value[12:16] + "-" + value[16:20] + "-" + value[20:], nil
}

// New creates a random version 4 UUID in canonical wire form.
func New() (string, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", err
	}
	id[6] = (id[6] & 0x0f) | 0x40
	id[8] = (id[8] & 0x3f) | 0x80
	raw := hex.EncodeToString(id[:])
	return raw[:8] + "-" + raw[8:12] + "-" + raw[12:16] + "-" + raw[16:20] + "-" + raw[20:], nil
}
