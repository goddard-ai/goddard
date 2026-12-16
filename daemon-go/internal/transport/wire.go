package transport

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strings"
	"unicode/utf8"
)

// MaxHandshakeMessageBytes is the WebSocket message limit before authentication.
const MaxHandshakeMessageBytes = 64 * 1024

// FirstMessage is either a hello or a pairing request. Pair requests never
// become authenticated connections; the pairing service resolves them.
type FirstMessage struct {
	Hello       *Hello
	PairRequest *PairRequest
}

type PairRequest struct {
	ProtocolVersion uint32
	DeviceName      string
}

// DecodeFirstMessage decodes the JSON payload of the first text message. The
// WebSocket layer must enforce frame limits and handle ping/close separately.
func DecodeFirstMessage(data []byte) (FirstMessage, error) {
	if len(data) > MaxHandshakeMessageBytes || !utf8.Valid(data) || !validSurrogates(data) {
		return FirstMessage{}, errors.New("invalid handshake message")
	}
	fields, err := objectFields(data, map[string]bool{"type": true})
	if err != nil {
		return FirstMessage{}, err
	}
	kind, err := stringField(fields, "type")
	if err != nil {
		return FirstMessage{}, err
	}
	known := map[string]bool{"type": true, "protocolVersion": true}
	switch kind {
	case "hello":
		known["token"] = true
		known["clientId"] = true
		known["resumeFrom"] = true
	case "pairRequest":
		known["deviceName"] = true
	default:
		return FirstMessage{}, errors.New("first message is not a hello or pair request")
	}
	fields, err = objectFields(data, known)
	if err != nil {
		return FirstMessage{}, err
	}
	version, err := numberField[uint32](fields, "protocolVersion")
	if err != nil {
		return FirstMessage{}, err
	}
	switch kind {
	case "hello":
		token, err := stringField(fields, "token")
		if err != nil {
			return FirstMessage{}, err
		}
		client, err := uuidField(fields, "clientId")
		if err != nil {
			return FirstMessage{}, err
		}
		var cursors []ReplayCursor
		if raw, ok := fields["resumeFrom"]; ok {
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
				return FirstMessage{}, errors.New("resumeFrom cannot be null")
			}
			var items []json.RawMessage
			if err := json.Unmarshal(raw, &items); err != nil {
				return FirstMessage{}, err
			}
			for _, item := range items {
				cursor, err := decodeCursor(item)
				if err != nil {
					return FirstMessage{}, err
				}
				cursors = append(cursors, cursor)
			}
		}
		return FirstMessage{Hello: &Hello{ProtocolVersion: version, Token: token, ClientID: client, ResumeFrom: cursors}}, nil
	case "pairRequest":
		name, err := stringField(fields, "deviceName")
		if err != nil {
			return FirstMessage{}, err
		}
		return FirstMessage{PairRequest: &PairRequest{ProtocolVersion: version, DeviceName: name}}, nil
	default:
		return FirstMessage{}, errors.New("first message is not a hello or pair request")
	}
}

func decodeCursor(data []byte) (ReplayCursor, error) {
	f, err := objectFields(data, map[string]bool{"sessionId": true, "runtimeId": true, "epoch": true, "sequence": true})
	if err != nil {
		return ReplayCursor{}, err
	}
	session, err := uuidField(f, "sessionId")
	if err != nil {
		return ReplayCursor{}, err
	}
	runtime, err := uuidField(f, "runtimeId")
	if err != nil {
		return ReplayCursor{}, err
	}
	epoch, err := uuidField(f, "epoch")
	if err != nil {
		return ReplayCursor{}, err
	}
	sequence, err := numberField[uint64](f, "sequence")
	if err != nil {
		return ReplayCursor{}, err
	}
	return ReplayCursor{SessionID: session, RuntimeID: runtime, Epoch: epoch, Sequence: sequence}, nil
}

// Only known fields are retained. serde ignores unknown fields but rejects
// duplicate known fields; Go's ordinary struct unmarshal accepts duplicates.
func objectFields(data []byte, known map[string]bool) (map[string]json.RawMessage, error) {
	d := json.NewDecoder(bytes.NewReader(data))
	t, err := d.Token()
	if err != nil || t != json.Delim('{') {
		return nil, errors.New("expected object")
	}
	out := make(map[string]json.RawMessage)
	for d.More() {
		t, err := d.Token()
		if err != nil {
			return nil, err
		}
		key, ok := t.(string)
		if !ok {
			return nil, errors.New("expected field name")
		}
		var raw json.RawMessage
		if err := d.Decode(&raw); err != nil {
			return nil, err
		}
		if known[key] {
			if _, exists := out[key]; exists {
				return nil, fmt.Errorf("duplicate field %s", key)
			}
			out[key] = raw
		}
	}
	if _, err := d.Token(); err != nil {
		return nil, err
	}
	var extra any
	if err := d.Decode(&extra); err != io.EOF {
		return nil, errors.New("trailing JSON")
	}
	return out, nil
}
func stringField(fields map[string]json.RawMessage, key string) (string, error) {
	raw, ok := fields[key]
	if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return "", fmt.Errorf("missing or null %s", key)
	}
	var value string
	if err := json.Unmarshal(raw, &value); err != nil {
		return "", err
	}
	return value, nil
}
func numberField[T uint32 | uint64](fields map[string]json.RawMessage, key string) (T, error) {
	var value T
	raw, ok := fields[key]
	if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return value, fmt.Errorf("missing or null %s", key)
	}
	if err := json.Unmarshal(raw, &value); err != nil {
		return value, err
	}
	return value, nil
}
func uuidField(fields map[string]json.RawMessage, key string) (string, error) {
	value, err := stringField(fields, key)
	if err != nil {
		return "", err
	}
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

// encoding/json replaces lone UTF-16 surrogates; serde_json rejects them.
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
