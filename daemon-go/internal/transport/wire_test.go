package transport

import (
	"strings"
	"testing"
)

func TestDecodeFirstMessage(t *testing.T) {
	const id = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	valid := `{"type":"hello","protocolVersion":21,"token":"secret","clientId":"` + id + `"}`
	tests := []struct {
		name, input string
		valid       bool
	}{
		{"hello defaults replay", valid, true},
		{"historical capability", strings.TrimSuffix(valid, "}") + `,"historicalTranscriptInvalidation":true}`, true},
		{"historical capability null", strings.TrimSuffix(valid, "}") + `,"historicalTranscriptInvalidation":null}`, false},
		{"historical capability wrong type", strings.TrimSuffix(valid, "}") + `,"historicalTranscriptInvalidation":"true"}`, false},
		{"duplicate historical capability", strings.TrimSuffix(valid, "}") + `,"historicalTranscriptInvalidation":true,"historicalTranscriptInvalidation":false}`, false},
		{"pair request", `{"type":"pairRequest","protocolVersion":21,"deviceName":"Phone"}`, true},
		{"simple UUID", strings.Replace(valid, id, "67E5504410B1426F9247BB680E5FE0C8", 1), true},
		{"braced UUID", strings.Replace(valid, id, "{"+id+"}", 1), true},
		{"URN UUID", strings.Replace(valid, id, "urn:uuid:"+id, 1), true},
		{"cursor", strings.TrimSuffix(valid, "}") + `,"resumeFrom":[{"sessionId":"` + id + `","runtimeId":"` + id + `","epoch":"` + id + `","sequence":18446744073709551615}]}`, true},
		{"missing version", strings.Replace(valid, `"protocolVersion":21,`, "", 1), false},
		{"null token", strings.Replace(valid, `"secret"`, "null", 1), false},
		{"bad UUID", strings.Replace(valid, id, "invalid", 1), false},
		{"duplicate known field", strings.TrimSuffix(valid, "}") + `,"token":"other"}`, false},
		{"duplicate unknown field ignored", strings.TrimSuffix(valid, "}") + `,"deviceName":1,"deviceName":2}`, true},
		{"null replay", strings.TrimSuffix(valid, "}") + `,"resumeFrom":null}`, false},
		{"missing cursor field", strings.TrimSuffix(valid, "}") + `,"resumeFrom":[{"sequence":0}]}`, false},
		{"negative version", strings.Replace(valid, `21`, `-1`, 1), false},
		{"fractional version", strings.Replace(valid, `21`, `21.0`, 1), false},
		{"unpaired surrogate", strings.Replace(valid, `secret`, `\ud800`, 1), false},
		{"surrogate pair", strings.Replace(valid, `secret`, `\ud83d\ude00`, 1), true},
		{"trailing value", valid + `{}`, false},
		{"oversized", strings.TrimSuffix(valid, "}") + `,"ignored":"` + strings.Repeat("x", MaxHandshakeMessageBytes) + `"}`, false},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			result, err := DecodeFirstMessage([]byte(tt.input))
			if (err == nil) != tt.valid {
				t.Fatalf("got %+v, error %v", result, err)
			}
			if err == nil && result.Hello != nil && result.Hello.ClientID != id {
				t.Fatalf("client UUID = %s", result.Hello.ClientID)
			}
		})
	}
	decoded, err := DecodeFirstMessage([]byte(strings.TrimSuffix(valid, "}") + `,"historicalTranscriptInvalidation":true}`))
	if err != nil || decoded.Hello == nil || !decoded.Hello.HistoricalTranscriptInvalidation {
		t.Fatalf("historical capability not decoded: %+v %v", decoded, err)
	}
}
